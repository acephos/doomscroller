//! Main screen + in-place configurable layout editor (banner top/bottom, row up/down,
//! column left/right, and moving/swapping individual buttons anywhere in the buttons section).

use super::ui::*;
use super::*;
use rune::{Anim, Spring, Transition, icon};
use serde::{Deserialize, Serialize};

const TALL: f32 = 84.0;
const LOW: f32 = 54.0;
const TIMELINE: f32 = 44.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Control {
    Like, Repost, Follow, Share,
    Thread, OpenMedia,
    Interested, NotInterested,
    Auto, Speed, Prev, Next,
    Mute, Volume, Refresh,
    Background, Quit,
}

impl Control {
    fn is_deed(self) -> bool { matches!(self, Self::Like | Self::Repost | Self::Follow | Self::Share) }
    fn fixed_w(self) -> Option<f32> {
        match self { Self::Mute | Self::Refresh => Some(58.0), Self::Prev | Self::Next => Some(72.0), _ => None }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Like => "like", Self::Repost => "repost", Self::Follow => "follow", Self::Share => "share",
            Self::Thread => "thread", Self::OpenMedia => "view", Self::Interested => "interested",
            Self::NotInterested => "notinterested", Self::Auto => "auto", Self::Speed => "speed",
            Self::Prev => "prev", Self::Next => "next", Self::Mute => "mute", Self::Volume => "volume",
            Self::Refresh => "refresh", Self::Background => "quit", Self::Quit => "exit",
        }
    }
    fn short(self, ig: bool) -> &'static str {
        match self {
            Self::Like => "Like", Self::Repost => "Repost", Self::Follow => "Follow", Self::Share => "Send",
            Self::Thread => if ig { "Comments" } else { "Thread" }, Self::OpenMedia => "Media",
            Self::Interested => "Like+", Self::NotInterested => "Less", Self::Auto => "Auto",
            Self::Speed => "Speed", Self::Prev => "Prev", Self::Next => "Next", Self::Mute => "Mute",
            Self::Volume => "Volume", Self::Refresh => "Refresh", Self::Background => "Bg", Self::Quit => "Quit",
        }
    }
}

fn row_key(items: &[Control]) -> String {
    let mut k = String::from("row:");
    for (i, c) in items.iter().enumerate() {
        if i > 0 { k.push(','); }
        k.push_str(c.key());
    }
    k
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Layout {
    #[serde(default)]
    pub banner_below: bool,
    pub rows: Vec<Vec<Control>>,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Layouts {
    pub x: Layout,
    pub ig: Layout,
}

impl Default for Layouts {
    fn default() -> Self { Self { x: Layout::default_x(), ig: Layout::default_ig() } }
}

impl Layouts {
    pub fn for_source(&self, src: &str) -> &Layout { if src == "ig" { &self.ig } else { &self.x } }
    pub fn for_source_mut(&mut self, src: &str) -> &mut Layout { if src == "ig" { &mut self.ig } else { &mut self.x } }
    /// Ensures saved IG layouts include the Comments (`Control::Thread`) button without disturbing custom rows.
    pub fn migrate(&mut self) {
        if !self.ig.rows.iter().flatten().any(|&c| c == Control::Thread) {
            if let Some(row) = self.ig.rows.iter_mut().find(|r| r.contains(&Control::OpenMedia)) {
                row.insert(0, Control::Thread);
            } else {
                let at = 1.min(self.ig.rows.len());
                self.ig.rows.insert(at, vec![Control::Thread]);
            }
        }
    }
}

impl Layout {
    pub fn default_x() -> Self {
        Self {
            banner_below: false,
            rows: vec![
                vec![Control::Like, Control::Repost, Control::Follow, Control::Share],
                vec![Control::Thread, Control::OpenMedia],
                vec![Control::Auto, Control::Speed],
                vec![Control::Mute, Control::Volume, Control::Refresh],
                vec![Control::Background, Control::Quit],
            ],
        }
    }
    pub fn default_ig() -> Self {
        Self {
            banner_below: false,
            rows: vec![
                vec![Control::Like, Control::Repost, Control::Follow, Control::Share],
                vec![Control::Thread, Control::OpenMedia],
                vec![Control::Interested, Control::NotInterested],
                vec![Control::Prev, Control::Auto, Control::Next],
                vec![Control::Mute, Control::Volume, Control::Refresh],
                vec![Control::Background, Control::Quit],
            ],
        }
    }
    pub fn move_row(&mut self, r: usize, by: isize) -> Option<usize> {
        let to = r.checked_add_signed(by)?;
        if r >= self.rows.len() || to >= self.rows.len() { return None; }
        self.rows.swap(r, to);
        Some(to)
    }
    pub fn swap_buttons(&mut self, (r1, c1): (usize, usize), (r2, c2): (usize, usize)) {
        if r1 >= self.rows.len() || r2 >= self.rows.len() || c1 >= self.rows[r1].len() || c2 >= self.rows[r2].len() { return; }
        if r1 == r2 {
            self.rows[r1].swap(c1, c2);
        } else {
            let b = self.rows[r2][c2];
            let a = std::mem::replace(&mut self.rows[r1][c1], b);
            self.rows[r2][c2] = a;
        }
    }
    pub fn move_button_horiz(&mut self, (r, c): (usize, usize), by: isize) -> Option<(usize, usize)> {
        let row = self.rows.get_mut(r)?;
        let to = c.checked_add_signed(by)?;
        if c >= row.len() || to >= row.len() { return None; }
        row.swap(c, to);
        Some((r, to))
    }
    pub fn move_button_vert(&mut self, (r, c): (usize, usize), by: isize) -> Option<(usize, usize)> {
        if r >= self.rows.len() || c >= self.rows[r].len() { return None; }
        let item = self.rows[r].remove(c);
        let emptied = self.rows[r].is_empty();
        if emptied { self.rows.remove(r); }
        let target_row = if by < 0 {
            if r == 0 {
                self.rows.insert(0, vec![item]);
                return Some((0, 0));
            }
            r - 1
        } else {
            let next = if emptied { r } else { r + 1 };
            if next >= self.rows.len() {
                self.rows.push(vec![item]);
                return Some((self.rows.len() - 1, 0));
            }
            next
        };
        let col = c.min(self.rows[target_row].len());
        self.rows[target_row].insert(col, item);
        Some((target_row, col))
    }
    pub fn split_button(&mut self, (r, c): (usize, usize)) -> Option<(usize, usize)> {
        if r >= self.rows.len() || c >= self.rows[r].len() || self.rows[r].len() <= 1 { return None; }
        let item = self.rows[r].remove(c);
        self.rows.insert(r + 1, vec![item]);
        Some((r + 1, 0))
    }
    /// Shifts a column left/right across every row in the buttons section that contains both columns.
    pub fn move_col(&mut self, col: Option<usize>, by: isize) -> Option<usize> {
        if let Some(c) = col {
            let to = c.checked_add_signed(by)?;
            let mut moved = false;
            for row in &mut self.rows {
                if c < row.len() && to < row.len() { row.swap(c, to); moved = true; }
            }
            moved.then_some(to)
        } else {
            for row in &mut self.rows {
                if row.len() > 1 {
                    if by < 0 { row.rotate_left(1); } else { row.rotate_right(1); }
                }
            }
            None
        }
    }
}

pub fn view(s: &Remote, w: f32, h: f32) -> El {
    let st = &s.status;
    let can_edit = s.online && st.open && st.viewing == 0 && !st.thread;
    let top = if s.editing && can_edit {
        edit_top_bar(s, w)
    } else {
        let extra = f32::from(u8::from(can_edit) + u8::from(s.leading.is_some())) + 1.0;
        let sw_w = w - extra * (52.0 + GAP);
        row().gap(GAP)
            .children(s.leading.map(|f| f()))
            .child(switch(sw_w, 52.0, [("x", "X", &icons::X), ("ig", "Instagram", &icons::INSTAGRAM)], usize::from(st.source == "ig")))
            .children(can_edit.then(|| glyph(s, "layout", "Customize layout", &icons::LAYOUT, (52.0, 52.0), |s, tx| { s.editing = true; s.picked = None; tx.instant(); })))
            .child(glyph(s, "accounts", "Accounts", &icons::PEOPLE, (52.0, 52.0), |s, _| { s.choosing = true; s.send("names"); }))
    };
    let rest = h - 52.0 - GAP;
    let page = if !s.online { offline(s, w, rest) }
        else if !st.open { closed(s, w, rest) }
        else if st.viewing > 0 { viewing(s, w, rest) }
        else { playing(s, w, rest) };
    col().w(w).h(h).gap(GAP).child(top).child(page)
}

fn edit_top_bar(s: &Remote, w: f32) -> El {
    let below = s.layout().banner_below;
    let swap_lbl = if below { "Banner ↑" } else { "Banner ↓" };
    let (done_w, reset_w) = (78.0, 74.0);
    let mid_w = w - done_w - reset_w - GAP * 2.0;
    row().gap(GAP)
        .child(plain("flip_banner", swap_lbl, (mid_w, 52.0), false, |s, _| s.edit_layout(|l| l.banner_below = !l.banner_below)))
        .child(plain("reset_layout", "Reset", (reset_w, 52.0), false, |s, _| {
            let ig = s.status.source == "ig";
            s.edit_layout(|l| *l = if ig { Layout::default_ig() } else { Layout::default_x() });
            s.picked = None;
        }))
        .child(plain("done_layout", "Done", (done_w, 52.0), true, |s, tx| { s.editing = false; s.picked = None; tx.instant(); }))
}

fn edit_controls_bar(s: &Remote, w: f32) -> El {
    let h = 44.0;
    if s.picked.is_some() {
        let cell = (w - GAP * 6.0) / 7.0;
        let btn = |k: &'static str, lbl: &'static str, f: fn(&mut Remote)| {
            plain(k, lbl, (cell, h), false, move |s, _| f(s))
        };
        row().key("editbar").gap(GAP)
            .child(btn("btn_l", "←", |s| { if let Some(p) = s.picked { let n = s.layout_mut().move_button_horiz(p, -1); if n.is_some() { s.picked = n; s.save_layouts(); } } }))
            .child(btn("btn_r", "→", |s| { if let Some(p) = s.picked { let n = s.layout_mut().move_button_horiz(p, 1); if n.is_some() { s.picked = n; s.save_layouts(); } } }))
            .child(btn("btn_u", "↑Row", |s| { if let Some(p) = s.picked { let n = s.layout_mut().move_button_vert(p, -1); if n.is_some() { s.picked = n; s.save_layouts(); } } }))
            .child(btn("btn_d", "↓Row", |s| { if let Some(p) = s.picked { let n = s.layout_mut().move_button_vert(p, 1); if n.is_some() { s.picked = n; s.save_layouts(); } } }))
            .child(btn("col_l", "Col←", |s| { if let Some((r, c)) = s.picked { if let Some(nc) = s.layout_mut().move_col(Some(c), -1) { s.picked = Some((r, nc)); s.save_layouts(); } } }))
            .child(btn("col_r", "Col→", |s| { if let Some((r, c)) = s.picked { if let Some(nc) = s.layout_mut().move_col(Some(c), 1) { s.picked = Some((r, nc)); s.save_layouts(); } } }))
            .child(btn("split", "+Row", |s| { if let Some(p) = s.picked { let n = s.layout_mut().split_button(p); if n.is_some() { s.picked = n; s.save_layouts(); } } }))
    } else {
        let half = (w - GAP) / 2.0;
        row().key("editbar").gap(GAP)
            .child(plain("cols_l", "Shift columns ←", (half, h), false, |s, _| s.edit_layout(|l| { l.move_col(None, -1); })))
            .child(plain("cols_r", "Shift columns →", (half, h), false, |s, _| s.edit_layout(|l| { l.move_col(None, 1); })))
    }
}

fn alone(key: &str, w: f32, h: f32, button: El, name: &str, detail: &str) -> El {
    let words = col().items_center().gap(8.0).child(centred(title(name), w - 40.0)).child(centred(body(detail, dim()), w - 60.0));
    screen(key, col().w(w).h(h).items_center().justify_center().gap(44.0).child(button).child(words))
}

fn offline(s: &Remote, w: f32, h: f32) -> El {
    if !s.tried { return alone("connecting", w, h, orb("wait", "Connecting", &icons::DESKTOP, dim(), |_, _| {}), "Connecting", "Looking for the computer"); }
    let at = s.address();
    let orb = orb("retry", "Try again", &icons::OFFLINE, orange(), |s, _| s.send("status"));
    if s.given() {
        let why = format!("No answer from {at}. Check that Tailscale is on, here and on the computer.");
        return alone("offline", w, h, orb, "Can't reach the computer", &why);
    }
    let why = format!("No answer from {at}. Check that Tailscale is on, here and on the computer, and that this is the computer's address.");
    col().w(w).h(h).gap(GAP)
        .child(alone("offline", w, h - 54.0 - GAP, orb, "Can't reach the computer", &why))
        .child(plain("readdress", "Change address", (w, 54.0), false, |s, _| crate::accounts::ask_address(s)))
}

fn closed(s: &Remote, w: f32, h: f32) -> El {
    let site = if s.status.source == "ig" { "Instagram" } else { "X" };
    alone("closed", w, h, orb("open", "Open", &icons::PLAY, accent(&s.status.source), |s, tx| s.tap("open", tx)), "Start scrolling", &format!("Opens {site} on the monitor"))
}

fn deed_for(post: &Post, st: &Status, c: Control) -> Option<Deed> {
    Some(match c {
        Control::Like => Deed { command: "like", name: if post.liked { "Liked" } else { "Like" }, off: &icons::HEART, lit: &icons::HEART_ON, on: post.liked, color: red() },
        Control::Repost => Deed { command: "repost", name: if post.reposted { "Reposted" } else { "Repost" }, off: &icons::REPOST, lit: &icons::REPOST, on: post.reposted, color: green() },
        Control::Follow => Deed { command: "follow", name: if post.following { "Following" } else { "Follow" }, off: &icons::FOLLOW, lit: &icons::FOLLOWING, on: post.following, color: blue() },
        Control::Share => Deed { command: "share", name: if post.shared { "Sent" } else { "Send to T3" }, off: &icons::SEND, lit: &icons::SEND_ON, on: post.shared, color: teal() },
        Control::OpenMedia => Deed { command: "view", name: if post.media == 1 { "Open" } else { "Open all" }, off: &icons::PHOTOS, lit: &icons::PHOTOS_ON, on: false, color: ink() },
        Control::Interested => Deed { command: "interested", name: "Interested", off: &icons::THUMB_UP, lit: &icons::THUMB_UP_ON, on: post.interested, color: violet() },
        Control::NotInterested => Deed { command: "notinterested", name: "Not interested", off: &icons::THUMB_DOWN, lit: &icons::THUMB_DOWN_ON, on: post.disliked, color: orange() },
        Control::Auto => Deed { command: "auto", name: if st.source == "ig" { "Auto next" } else { "Auto scroll" }, off: &icons::PLAY, lit: &icons::PLAY, on: st.auto, color: green() },
        _ => return None,
    })
}

fn playing(s: &Remote, w: f32, h: f32) -> El {
    let st = &s.status;
    let ig = st.source == "ig";
    let post = st.post.clone().unwrap_or_default();
    let opens = post.media > usize::from(ig);
    let layout = s.layout();

    if st.thread {
        let stage = (h - TALL - LOW - 64.0 - GAP * 3.0).max(140.0);
        let deeds: &[Control] = if ig {
            &[Control::Follow, Control::Share]
        } else {
            &[Control::Like, Control::Repost, Control::Follow, Control::Share]
        };
        let deeds_row = render_row(s, deeds, 0, &post, w, TALL, false);
        let vol_row = render_row(s, &[Control::Mute, Control::Volume, Control::Refresh], 1, &post, w, LOW, false);
        let back_lbl = match (ig, st.depth > 1) {
            (true, true) => "Back to comments",
            (true, false) => "Back to reel",
            (false, true) => "Back to thread",
            (false, false) => "Back to the feed",
        };
        let nav = if st.can_dive {
            let dive_lbl = format!("Replies · {}", count(post.replies));
            let half = (w - GAP) / 2.0;
            let dive_btn = surface(press("dive", &dive_lbl, |s, tx| s.tap("dive", tx)), blue())
                .size(half, 64.0).radius(64.0 * 0.36)
                .child(row().items_center().gap(8.0).child(icon(&icons::THREAD, 19.0).color(black())).child(label(dive_lbl, black())));
            row().key("thread_nav").gap(GAP)
                .child(plain("back", back_lbl, (half, 64.0), true, |s, tx| s.tap("back", tx)))
                .child(dive_btn)
        } else if st.depth > 1 {
            let half = (w - GAP) / 2.0;
            let exit_lbl = if ig { "Back to reel" } else { "Back to feed" };
            row().key("thread_nav").gap(GAP)
                .child(plain("back", back_lbl, (half, 64.0), true, |s, tx| s.tap("back", tx)))
                .child(plain("close_thread", exit_lbl, (half, 64.0), false, |s, tx| s.tap("close_thread", tx)))
        } else {
            plain("back", back_lbl, (w, 64.0), true, |s, tx| s.tap("back", tx))
        };
        let mut c = col().key("live").w(w).h(h).gap(GAP);
        c = if layout.banner_below { c.child(deeds_row).child(vol_row).child(nav).child(pad(s, w, stage)) }
            else { c.child(pad(s, w, stage)).child(deeds_row).child(vol_row).child(nav) };
        return c;
    }

    let editing = s.editing;
    let mut visible_rows: Vec<(usize, Vec<Control>, f32)> = Vec::new();
    for (r, items) in layout.rows.iter().enumerate() {
        let shown: Vec<Control> = items.iter().copied().filter(|&c| editing || c != Control::OpenMedia || opens).collect();
        if shown.is_empty() { continue; }
        let row_h = if !editing && shown.iter().all(|c| c.is_deed()) && shown.len() >= 2 { TALL } else { LOW };
        visible_rows.push((r, shown, row_h));
    }
    let edit_bar_h = if editing { 44.0 + GAP } else { 0.0 };
    let btns_h: f32 = visible_rows.iter().map(|(_, _, rh)| *rh).sum::<f32>() + GAP * visible_rows.len().saturating_sub(1) as f32 + edit_bar_h;
    let stage = (h - btns_h - GAP).max(120.0);

    let mut buttons = col().key("buttons").w(w).gap(GAP);
    if editing { buttons = buttons.child(edit_controls_bar(s, w)); }
    for (r, items, rh) in visible_rows {
        buttons = buttons.child(render_row(s, &items, r, &post, w, rh, editing));
    }

    let mut page = col().key("live").w(w).h(h).gap(GAP);
    page = if layout.banner_below { page.child(buttons).child(pad(s, w, stage)) }
        else { page.child(pad(s, w, stage)).child(buttons) };
    page
}

fn render_row(s: &Remote, items: &[Control], r: usize, post: &Post, w: f32, rh: f32, editing: bool) -> El {
    let row_arrow = 30.0;
    let inner_w = if editing { w - (row_arrow + 6.0) * 2.0 } else { w };
    // Compute widths: fixed controls keep their compact width when sharing a row with flexible controls.
    let flex_count = items.iter().filter(|c| c.fixed_w().is_none()).count();
    let fixed_sum: f32 = if flex_count > 0 && !editing { items.iter().filter_map(|c| c.fixed_w()).sum() } else { 0.0 };
    let gaps = GAP * items.len().saturating_sub(1) as f32;
    let flex_w = if flex_count > 0 && !editing { (inner_w - fixed_sum - gaps) / flex_count as f32 } else { (inner_w - gaps) / items.len().max(1) as f32 };

    let ig = s.status.source == "ig";
    let mut inner = row().key(row_key(items)).gap(GAP).items_center();
    for (c_idx, &ctrl) in items.iter().enumerate() {
        let cw = if !editing && flex_count > 0 { ctrl.fixed_w().unwrap_or(flex_w) } else { flex_w };
        if editing {
            let picked = s.picked == Some((r, c_idx));
            let fill = if picked { blue().alpha(0.28) } else { raised() };
            let border_c = if picked { blue() } else { ink().alpha(0.14) };
            let short = ctrl.short(ig);
            inner = inner.child(
                press(format!("ed_{}_{}", ctrl.key(), r), short, move |s, _| {
                    match s.picked {
                        None => s.picked = Some((r, c_idx)),
                        Some(p) if p == (r, c_idx) => s.picked = None,
                        Some(p) => { s.edit_layout(|l| l.swap_buttons(p, (r, c_idx))); s.picked = None; }
                    }
                })
                .size(cw, rh).radius(18.0).fill(fill).border(if picked { 2.0 } else { 1.0 }, border_c)
                .child(small(short, if picked { ink() } else { dim() }).truncate()),
            );
        } else {
            inner = inner.child(render_control(s, ctrl, post, cw, rh));
        }
    }
    if !editing { return inner; }
    let move_btn = |k: String, i: &'static rune::Icon, by: isize| {
        surface(press(k, "Move row", move |s, _| {
            if let Some(nr) = s.layout_mut().move_row(r, by) {
                if let Some((pr, pc)) = s.picked && pr == r { s.picked = Some((nr, pc)); }
                s.save_layouts();
            }
        }), raised()).size(row_arrow, rh).radius(12.0).child(icon(i, 14.0).color(ink()))
    };
    row().key(format!("erow{r}")).w(w).gap(6.0).items_center()
        .child(move_btn(format!("ru{r}"), &icons::UP, -1))
        .child(inner)
        .child(move_btn(format!("rd{r}"), &icons::DOWN, 1))
}

fn render_control(s: &Remote, ctrl: Control, post: &Post, w: f32, h: f32) -> El {
    let st = &s.status;
    if let Some(d) = deed_for(post, st, ctrl) {
        return if h > LOW + 4.0 { deed(s, &d, w, h) } else { wide(s, &d, w, h) };
    }
    match ctrl {
        Control::Thread => {
            let ig = st.source == "ig";
            let (name, text_lbl) = if ig {
                ("Comments", match post.replies { 0 => "Comments".into(), n => format!("Comments · {}", count(n)) })
            } else {
                ("Open thread", match post.replies { 0 => "Open thread".into(), n => format!("Thread · {}", count(n)) })
            };
            surface(press("thread", name, |s, tx| s.tap("thread", tx)), raised()).size(w, h).radius(20.0)
                .child(row().items_center().gap(9.0).child(hop(s, "thread", &icons::THREAD, 20.0, ink())).child(label(text_lbl, ink())))
        }
        Control::Speed => {
            let step = |key: &'static str, name: &str, i| press(key, name, move |s, tx| s.tap(key, tx)).size(52.0, h).child(hop(s, key, i, 18.0, ink()));
            row().key("speed").size(w, h).radius(20.0).continuous_corners().fill(raised()).items_center().justify_between()
                .child(step("slower", "Slower", &icons::MINUS))
                .child(col().items_center().child(label(st.speed.to_string(), ink())).child(text("Speed").font(TextStyle::new(11.0, 600.0).lh(13.0)).color(dim())))
                .child(step("faster", "Faster", &icons::PLUS))
        }
        Control::Prev => glyph(s, "prev", "Previous", &icons::UP, (w, h), |s, tx| s.tap("prev", tx)),
        Control::Next => glyph(s, "next", "Next", &icons::DOWN, (w, h), |s, tx| s.tap("next", tx)),
        Control::Mute => {
            let silent = st.muted || st.volume.unwrap_or(0) == 0;
            let (name, sign) = if silent { ("Sound off", &icons::MUTED) } else { ("Sound on", &icons::SOUND) };
            surface(press("mute", name, |s, tx| s.tap("mute", tx)), raised()).size(w, h).radius(20.0)
                .child(hop(s, "mute", sign, 20.0, if silent { dim() } else { ink() }))
        }
        Control::Refresh => {
            surface(press("refresh", "Refresh", |s, tx| s.tap("refresh", tx)), raised()).size(w, h).radius(20.0)
                .child(if st.refreshing { turning(&icons::REFRESH, 20.0, ink()) } else { hop(s, "refresh", &icons::REFRESH, 20.0, ink()) })
        }
        Control::Volume => volume_slider(s, w, h),
        Control::Background => surface(press("quit", "Background", |s, tx| s.tap("quit", tx)), raised()).size(w, h).radius(20.0)
            .child(row().items_center().gap(9.0).child(hop(s, "quit", &icons::DOWN, 19.0, ink())).child(label("Background", ink()))),
        Control::Quit => surface(press("exit", "Quit", |s, tx| s.tap("exit", tx)), raised()).size(w, h).radius(20.0)
            .child(row().items_center().gap(9.0).child(hop(s, "exit", &icons::POWER, 19.0, red())).child(label("Quit", red()))),
        _ => el().size(w, h),
    }
}

fn volume_slider(s: &Remote, track: f32, h: f32) -> El {
    let st = &s.status;
    let level = st.volume.unwrap_or(0);
    let silent = st.muted || level == 0;
    let words = match st.volume { None => "No speaker".into(), Some(_) if st.muted => "Sound off".into(), Some(l) => format!("{l}%") };
    let line = |c: Color| row().size(track, h).px(20.0).items_center().justify_between().child(static_label("Volume", c)).child(static_label(words.clone(), c)).absolute(0.0, 0.0);
    let full = if silent { 0.0 } else { track * f32::from(level) / 100.0 };
    el().key("volume").role("slider").label(format!("Volume {words}")).size(track, h).radius(20.0).continuous_corners().clip_rounded(20.0)
        .fill(raised()).press_scale(0.985).child(line(ink()))
        .child(el().key("level").size(full, h).absolute(0.0, 0.0).clip_rounded(0.0).fill(ink())
            .motion(if s.turning.is_some() { Spring::new(0.05, 0.0) } else { Spring::new(0.3, 0.0) }).child(line(black())))
        .on_drag(|s: &mut Remote, d: &mut Drag, tx: &mut Tx| s.drag_volume(d, tx)).touch_drags_at_once()
}

fn pad(s: &Remote, w: f32, h: f32) -> El {
    let (st, inner, glow) = (&s.status, w - 44.0, accent(&s.status.source));
    let plays = st.source == "x" && st.video;
    let timed = timeline(s, w - 24.0);
    let mut face = el().key("pad").role("button").label("Scroll pad").size(w, h).radius(32.0).continuous_corners().clip_rounded(32.0)
        .fill(card()).radial_gradient([0.5, -0.1], [w * 1.1, h * 0.9], [(0.0, card().mix(glow, 0.34)), (1.0, card())])
        .on_drag(|s: &mut Remote, d: &mut Drag, tx: &mut Tx| s.drag(d, tx)).touch_drags_at_once();
    if s.editing {
        face = face.child(
            col().size(w, h).items_center().justify_center().gap(6.0)
                .child(title("Big Banner"))
                .child(centred(body(if s.picked.is_some() { "Tap another button to swap, or use ← → ↑Row ↓Row Col← Col→" } else { "Tap any button to move/swap it, or ↑ ↓ beside any row" }, dim()), inner))
                .absolute(0.0, 0.0),
        );
    } else if let Some(post) = &st.post {
        let lines = (((h - if timed.is_some() { 230.0 } else { 190.0 }) / 23.0) as usize).max(2);
        face = face.child(
            story(post, st.thread && st.can_dive, inner, if plays { inner - 60.0 } else { inner }, lines)
                .key(post.id.clone()).absolute(22.0, 22.0).offset(s.pull.0, s.pull.1)
                .offset_motion(if s.held { Anim::INSTANT } else { Spring::new(0.35, 0.25).into() })
                .transition(replace(Transition::offset(0.0, 30.0 * s.way), Spring::new(0.3, 0.1))),
        );
    } else {
        let (name, detail) = match &s.shared {
            Some(link) => ("Opening", if link.site() == "x" { "Finding your post" } else { "Finding your reel" }),
            None if st.signed_out => ("Not signed in", "Add your account under Accounts, at the top right."),
            None => ("Loading", "Getting the first posts"),
        };
        face = face.child(col().size(w, h).items_center().justify_center().gap(6.0).child(title(name)).child(centred(body(detail, dim()), inner)).absolute(0.0, 0.0)
            .key(name).transition(replace(Transition::identity(), Spring::new(0.2, 0.0))));
    }
    let play = (!s.editing && plays).then(|| {
        let (name, i) = if st.paused { ("Play", &icons::PLAY) } else { ("Pause", &icons::PAUSE) };
        surface(press("pause", name, |s, tx| s.tap("pause", tx)), ink().alpha(0.14)).size(48.0, 48.0).radius(24.0)
            .child(hop(s, "pause", i, 20.0, ink())).absolute(w - 66.0, 18.0)
    });
    let face = face.children(pulled(s, w)).child(foot(s, w).absolute(0.0, h - 56.0)).children(burst(s, w, h));
    let timed = (!s.editing).then_some(timed).flatten().map(|t| t.absolute(12.0, h - 56.0 - TIMELINE + 6.0));
    el().key("stage").size(w, h).child(face.absolute(0.0, 0.0)).children(timed).children(play)
}

fn burst(s: &Remote, w: f32, h: f32) -> Option<El> {
    let (act, n) = s.burst?;
    let (sign, c) = match act {
        "like" => (&icons::HEART_ON, red()), "repost" => (&icons::REPOST, green()), "follow" => (&icons::FOLLOWING, blue()),
        "share" => (&icons::SEND_ON, teal()), "interested" => (&icons::THUMB_UP_ON, violet()), _ => (&icons::THUMB_DOWN_ON, orange()),
    };
    let area = s.burst_at.map_or((w, h), |(x, y)| (x.clamp(70.0, w - 70.0) * 2.0, y.clamp(70.0, h - 70.0) * 2.0));
    Some(crate::burst::burst(sign, c, n, 112.0, area))
}

fn pulled(s: &Remote, w: f32) -> Option<El> {
    if s.pulling == 0.0 { return None; }
    let part = (s.pulling / ENOUGH).min(1.0);
    let (fill, color) = if part < 1.0 { (raised(), ink()) } else { (ink(), black()) };
    let sign = el().size(44.0, 44.0).radius(22.0).center().fill(fill).opacity(part).scale(0.5 + part * 0.5)
        .child(icon(&icons::REFRESH, 20.0).color(color).rotate(s.pulling / 30.0));
    Some(row().key("pulled").w(w).absolute(0.0, (s.pull.1 + 22.0) / 2.0 - 22.0).justify_center().child(sign))
}

fn timeline(s: &Remote, w: f32) -> Option<El> {
    let st = &s.status;
    if !st.video || st.length < 1.0 { return None; }
    let clock = |secs: f32| format!("{}:{:02}", secs as u32 / 60, secs as u32 % 60);
    let long = w - TIME_W * 2.0;
    let done = (st.time / st.length).clamp(0.0, 1.0) * long;
    let (thick, knob) = if s.scrubbing { (8.0, 20.0) } else { (4.0, 12.0) };
    let quick = Spring::new(if s.scrubbing { 0.05 } else { 0.25 }, 0.0);
    let mid = |h: f32| (TIMELINE - h) / 2.0;
    let bar = |k: &str, bw: f32, c: Color| el().key(k.to_owned()).size(bw, thick).radius(thick / 2.0).absolute(TIME_W, mid(thick)).fill(c).motion(quick);
    Some(el().key("timeline").role("slider").label(format!("{} of {}", clock(st.time), clock(st.length))).size(w, TIMELINE)
        .child(row().size(TIME_W, TIMELINE).center().child(small(clock(st.time), dim())).absolute(0.0, 0.0))
        .child(row().size(TIME_W, TIMELINE).center().child(small(clock(st.length), dim())).absolute(w - TIME_W, 0.0))
        .child(bar("all", long, ink().alpha(0.2))).child(bar("done", done, ink()))
        .child(el().key("knob").size(knob, knob).radius(knob / 2.0).absolute(TIME_W + done - knob / 2.0, mid(knob)).fill(ink()).motion(quick))
        .on_drag(|s: &mut Remote, d: &mut Drag, tx: &mut Tx| s.scrub(d, tx)).touch_drags_at_once())
}

fn story(post: &Post, can_dive: bool, w: f32, name_w: f32, lines: usize) -> El {
    let meta = if can_dive {
        let rep = if post.replies == 1 { "1 reply ▸".into() } else { format!("{} replies ▸", count(post.replies)) };
        row().gap(10.0).items_center()
            .child(small(format!("{} likes", count(post.likes)), dim()))
            .child(small(rep, blue()))
    } else {
        small(format!("{} likes", count(post.likes)), dim())
    };
    col().w(w).gap(14.0)
        .child(col().w(name_w).gap(1.0).child(heading(post.author.clone()).truncate()).child(small(format!("@{}", post.handle), dim()).truncate()))
        .child(body(post.text.clone(), ink().alpha(0.88)).w(w).wrap().max_lines(lines))
        .child(meta)
}

fn foot(s: &Remote, w: f32) -> El {
    let st = &s.status;
    let (i, words, color) = if !s.toast.is_empty() { (None, s.toast.clone(), ink()) }
        else if s.pulling > 0.0 { (Some(&icons::REFRESH), if s.pulling < ENOUGH { "Pull to refresh" } else { "Let go to refresh" }.into(), ink()) }
        else if !st.note.is_empty() { (None, st.note.clone(), orange()) }
        else if st.paused && (st.source == "ig" || st.thread) { (Some(&icons::PLAY), "Paused. Tap to play".into(), ink()) }
        else if st.thread && st.can_dive { (Some(&icons::THREAD), "Swipe to browse · Tap for replies".into(), blue()) }
        else if st.thread && st.source == "ig" { (Some(&icons::THREAD), "Swipe comments · Tap Back when done".into(), dim()) }
        else if st.thread && st.video { (Some(&icons::PAUSE), "Swipe to read, tap to pause".into(), dim()) }
        else if st.thread { (Some(&icons::THREAD), "Swipe to read, tap to go back".into(), dim()) }
        else if st.source == "x" && st.post.as_ref().is_some_and(|p| p.media > 0) { (Some(&icons::PHOTOS), "Tap to open, swipe left for media".into(), dim()) }
        else if st.source == "x" { (Some(&icons::THREAD), "Tap to open, double tap to like".into(), dim()) }
        else { (Some(&icons::PAUSE), "Tap to pause, double tap to like".into(), dim()) };
    let line = row().items_center().gap(7.0).children(i.map(|i| icon(i, 13.0).color(color)))
        .child(small(words.clone(), color).max_lines(2)).key(words).transition(replace(Transition::identity(), Spring::new(0.2, 0.0)));
    row().size(w, 56.0).px(22.0).items_center().justify_center().child(line)
}

fn viewing(s: &Remote, w: f32, h: f32) -> El {
    let st = &s.status;
    let many = st.post.as_ref().map_or(1, |p| p.media).max(1);
    let stage = h - LOW - 64.0 - GAP * 2.0;
    let dots: Vec<El> = (0..many.min(12)).filter(|_| many > 1).map(|i| {
        let here = i + 1 == st.viewing;
        el().key(format!("dot{i}")).size(if here { 26.0 } else { 8.0 }, 8.0).radius(4.0)
            .fill(if here { ink() } else { ink().alpha(0.25) }).motion(Spring::new(0.35, 0.2))
    }).collect();
    let face = el().key("pad").role("button").label("Photo pad").size(w, stage).radius(32.0).continuous_corners().fill(card())
        .on_drag(|s: &mut Remote, d: &mut Drag, tx: &mut Tx| s.drag(d, tx)).touch_drags_at_once()
        .child(col().size(w, stage).items_center().justify_center().gap(22.0)
            .child(if st.video {
                el().size(96.0, 96.0).radius(48.0).center().fill(ink().alpha(0.14)).child(hop(s, "pause", if st.paused { &icons::PLAY } else { &icons::PAUSE }, 36.0, ink()))
            } else { icon(&icons::PHOTOS_ON, 44.0).color(ink()) })
            .child(title(if many > 1 { format!("{} of {many}", st.viewing) } else { "Open on the monitor".into() }))
            .child(row().gap(7.0).children(dots))
            .children(match (many > 1, st.video) {
                (true, true) => Some("Swipe for the next one, tap to pause"), (true, false) => Some("Swipe for the next one"),
                (false, true) => Some("Tap to pause"), (false, false) => None,
            }.map(|hint| body(if st.paused && st.video { "Paused. Tap to play" } else { hint }, dim()))))
        .children(burst(s, w, stage));
    let timed = timeline(s, w - 24.0).map(|t| t.absolute(12.0, stage - TIMELINE - 16.0));
    let face = el().key("stage").size(w, stage).child(face.absolute(0.0, 0.0)).children(timed);
    let post = st.post.clone().unwrap_or_default();
    let vol = render_row(s, &[Control::Mute, Control::Volume, Control::Refresh], 0, &post, w, LOW, false);
    let name = if st.thread { "Back to the thread" } else { "Back to the feed" };
    let back = |bw| plain("view", name, (bw, 64.0), true, |s, tx| s.tap("view", tx));
    let nav = if many == 1 { back(w) } else {
        row().gap(GAP)
            .child(glyph(s, "prev", "Previous", &icons::LEFT, (72.0, 64.0), |s, tx| s.tap("prev", tx)))
            .child(back(w - 164.0))
            .child(glyph(s, "next", "Next", &icons::RIGHT, (72.0, 64.0), |s, tx| s.tap("next", tx)))
    };
    let mut c = col().key("live").w(w).h(h).gap(GAP);
    c = if s.layout().banner_below { c.child(vol).child(nav).child(face) } else { c.child(face).child(vol).child(nav) };
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_moves_banner_rows_columns_and_buttons() {
        let mut l = Layout::default_x();
        assert!(!l.banner_below);
        l.banner_below = true;
        assert_eq!(l.move_row(0, 1), Some(1));
        assert_eq!(l.rows[1][0], Control::Like);
        assert_eq!(l.move_button_horiz((1, 0), 1), Some((1, 1)));
        assert_eq!(l.rows[1][1], Control::Like);
        l.swap_buttons((1, 1), (0, 0));
        assert_eq!(l.rows[0][0], Control::Like);
        assert_eq!(l.move_col(Some(0), 1), Some(1));
        assert_eq!(l.rows[0][1], Control::Like);
        let moved = l.move_button_vert((0, 1), 1).unwrap();
        assert_eq!(l.rows[moved.0][moved.1], Control::Like);
        let json = serde_json::to_string(&l).unwrap();
        assert_eq!(serde_json::from_str::<Layout>(&json).unwrap(), l);
    }

    #[test]
    fn ig_layout_includes_and_migrates_comments_button() {
        assert!(Layout::default_ig().rows.iter().flatten().any(|&c| c == Control::Thread));
        let mut saved = Layouts {
            x: Layout::default_x(),
            ig: Layout {
                banner_below: true,
                rows: vec![
                    vec![Control::Like, Control::Follow, Control::Share],
                    vec![Control::OpenMedia],
                    vec![Control::Background, Control::Quit],
                ],
            },
        };
        saved.migrate();
        assert!(saved.ig.banner_below);
        assert_eq!(saved.ig.rows[1], vec![Control::Thread, Control::OpenMedia]);
    }
}
