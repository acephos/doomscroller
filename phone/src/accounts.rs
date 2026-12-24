//! Account selection, computer address setup, and remote sign-in screen (raw binary JPEG stream).

use super::ui::*;
use super::*;
use rune::{SurfaceFit, icon, secret_input, text_input};

impl Remote {
    pub(super) fn turn_to(&mut self, page: Option<Page>) {
        if page.is_none() {
            (self.picture, self.coming) = (None, None);
            (self.typed, self.secret) = (TextEdit::new(""), SecretInput::empty());
        }
        self.page = page;
    }
    pub(super) fn recv_jpeg(&mut self, bytes: Vec<u8>) {
        if let Some(images) = &self.images { self.coming = Some(images.load(bytes)); }
    }
    pub(super) fn leave_page(&mut self, tx: &mut Tx) { self.send("page cancel"); self.turn_to(None); self.signed_in(tx); }
    /// The sign-in page is gone, so the link that asked for it opens with the account now in use.
    pub(super) fn signed_in(&mut self, tx: &mut Tx) {
        if let Some(link) = self.signing.take() { tx.instant(); self.hand_over(link.plain()); }
    }
    fn type_it(&mut self, secret: bool) {
        let typed = if secret {
            let t = self.secret.expose_secret(str::to_owned);
            self.secret = SecretInput::empty();
            t
        } else {
            let t = self.typed.text.to_owned();
            self.typed = TextEdit::new("");
            t
        };
        self.send(if typed.is_empty() { "page key Enter".into() } else { format!("page type {typed}") });
    }
}

pub(super) fn list(s: &Remote, w: f32, h: f32) -> El {
    let back = row().w(w).h(52.0).items_center().justify_between().child(title("Accounts"))
        .child(glyph(s, "done", "Done", &icons::CLOSE, (52.0, 52.0), |s, _| (s.choosing, s.leaving) = (false, String::new())));
    let mut page = col().w(w).h(h).gap(26.0).child(back);
    let (pw, ph) = page_size(w, h);
    for (slug, name, logo) in [("x", "X", &icons::X), ("ig", "Instagram", &icons::INSTAGRAM)] {
        let mut group = col().w(w).radius(26.0).continuous_corners().fill(card()).padding(8.0).gap(4.0);
        for account in s.status.accounts.iter().filter(|a| a.source == slug) { group = group.child(person(s, slug, account, w - 16.0)); }
        group = group.child(press(format!("add {slug}"), "Add account", move |s, _| { s.leaving.clear(); s.send(format!("signin {slug} {pw} {ph}")); })
            .size(w - 16.0, 54.0).radius(19.0).press_fill(raised())
            .child(row().w(w - 48.0).items_center().gap(12.0).child(icon(&icons::PLUS, 18.0).color(dim())).child(label("Add account", dim()))));
        let top = row().pl(8.0).items_center().gap(8.0).child(icon(logo, 18.0).color(ink())).child(label(name, ink()));
        page = page.child(col().gap(10.0).child(top).child(group));
    }
    if s.given() { return page; }
    page.child(rune::spacer()).child(plain("address", "Computer address", (w, 54.0), false, |s, _| ask_address(s)))
}

pub(super) fn ask_address(s: &mut Remote) {
    if s.given() { return; }
    s.typed = TextEdit::new(saved_address().unwrap_or_default());
    (s.asking, s.choosing) = (true, false);
}

fn person(s: &Remote, slug: &str, a: &Account, w: f32) -> El {
    let id = format!("{slug}:{}", a.dir);
    let (choose, leave, sure) = (id.clone(), id.clone(), s.leaving == id);
    let side = if sure { 104.0 } else { 54.0 };
    let tick = if a.on { icon(&icons::CHECK, 18.0).color(green()) } else { el().size(18.0, 18.0) };
    let main = press(format!("use {id}"), a.name.clone(), move |s, _| {
        s.leaving.clear();
        let (src, dir) = choose.split_once(':').unwrap_or_default();
        for acc in &mut s.status.accounts { if acc.source == src { acc.on = acc.dir == dir; } }
        s.act(format!("use:{choose}"));
    }).size(w - side - 4.0, 54.0).radius(19.0).fill(if a.on { raised() } else { card() })
        .child(row().w(w - side - 36.0).items_center().gap(12.0).child(tick).child(label(a.name.clone(), ink()).truncate()));
    let out = press(format!("leave {id}"), if sure { "Really sign out" } else { "Sign out" }, move |s, _| {
        if s.leaving == leave { s.leaving.clear(); s.send(format!("signout:{leave}")); } else { s.leaving.clone_from(&leave); }
    }).size(side, 54.0).radius(19.0).fill(if sure { red() } else { card() })
        .child(if sure { small("Sign out?", ink()) } else { icon(&icons::SIGN_OUT, 19.0).color(dim()) });
    row().gap(4.0).child(main).child(out)
}

fn field(e: El, w: f32) -> El { e.color(ink()).w(w).h(54.0).px(16.0).py(15.0).radius(19.0).fill(raised()) }

pub(super) fn address(s: &Remote, w: f32, h: f32) -> El {
    let save = |s: &mut Remote| {
        let addr = s.typed.text.trim().trim_start_matches("http://").trim_end_matches('/').to_owned();
        s.own_address = crate::net::is_this_device(&addr);
        if !addr.is_empty() && !s.own_address { save_address(&addr); s.typed = TextEdit::new(""); s.connect(addr); }
    };
    let (help, tint) = if s.own_address { ("That is this device's own address. In the Tailscale app, tap the computer in the list and copy the address shown there.", orange()) }
        else { ("In the Tailscale app, tap the computer in the list and type its address here, not the one at the top: that is this device.", dim()) };
    let words = col().items_center().gap(8.0).child(title("Find the computer")).child(centred(body(help, tint), w - 40.0));
    let input = field(text_input(&s.typed, TextStyle::new(17.0, 500.0)).single_line(), w)
        .on_edit(|s: &mut Remote| &mut s.typed).key("where").label("Computer address").placeholder("100.x.y.z", dim())
        .on_submit(move |s: &mut Remote, _: &mut Tx| save(s));
    col().w(w).h(h).items_center().pt(h * 0.1).gap(26.0).child(icon(&icons::DESKTOP, 56.0).color(ink())).child(words)
        .child(col().gap(GAP).child(input).child(plain("connect", "Connect", (w, 54.0), true, move |s, _| save(s))))
}

pub(super) fn page_size(w: f32, h: f32) -> (u32, u32) { (w as u32, (h - 2.0 * (54.0 + GAP)) as u32) }

pub(super) fn sign_in(s: &Remote, page: &Page, w: f32, h: f32, keyboard: f32) -> El {
    let ((pw, ph), secret) = (page_size(w, h), page.field == "secret");
    let (pw, ph) = (pw as f32, ph as f32);
    let mut sheet = el().key("page").role("button").label("Sign-in page").size(pw, ph).radius(22.0).clip_rounded(22.0).fill(card())
        .on_drag(|s: &mut Remote, d: &mut Drag, _: &mut Tx| match d.phase {
            Phase::Down => d.data = 0.0,
            Phase::Move if d.dy.abs() > 8.0 => {
                let by = (d.data - d.dy).round();
                if by != 0.0 { d.data = d.dy; s.send(format!("page wheel {:.0} {:.0} {by}", d.x, d.y)); }
            }
            Phase::Up if !d.cancelled && d.dx.abs() < 10.0 && d.dy.abs() < 10.0 => s.send(format!("page tap {:.0} {:.0}", d.x, d.y)),
            _ => {}
        }).touch_drags_at_once();
    sheet = match &s.picture {
        Some(pic) => sheet.pixels_fit(pic.pixels(), SurfaceFit::Fill),
        None => sheet.center().child(centred(body(if page.failed.is_empty() { "Opening the sign-in page" } else { &page.failed }, ink()), pw - 60.0)),
    };
    let style = TextStyle::new(17.0, 500.0);
    let inp = if secret { secret_input(&s.secret, style).on_secret_edit(|s: &mut Remote| &mut s.secret) }
        else { text_input(&s.typed, style).single_line().on_edit(|s: &mut Remote| &mut s.typed) };
    let inp = field(inp, w - 96.0 - GAP).key(if secret { "secret" } else { "typed" }).label("Type here")
        .placeholder(if secret { "Password" } else { "Tap a box above, then type" }, dim())
        .on_submit(move |s: &mut Remote, _: &mut Tx| s.type_it(secret));
    let key = |name: &'static str, k: &'static str, i| glyph(s, k, name, i, (72.0, 54.0), move |s, _| s.send(format!("page key {k}")));
    col().w(w).h(h).clip_rounded(0.0).child(
        col().gap(GAP).mt(-keyboard).child(sheet)
            .child(row().gap(GAP).child(inp).child(plain("put", "Type it", (96.0, 54.0), true, move |s, _| s.type_it(secret))))
            .child(row().gap(GAP).child(plain("cancel", "Cancel", (w - 164.0, 54.0), false, |s, tx| s.leave_page(tx))).child(key("Delete", "Backspace", &icons::DELETE)).child(key("Enter", "Enter", &icons::ENTER))),
    )
}
