//! Choosing between accounts, and signing in to another one.

use super::ui::*;
use super::*;
use rune::{SurfaceFit, icon, secret_input, text_input};

impl Remote {
    /// A new picture of the sign-in page, or its end.
    pub(super) fn turn_to(&mut self, page: Option<Page>) {
        match (&page, &self.images) {
            (Some(page), Some(images)) if !page.jpeg.is_empty() => {
                self.coming = Some(images.load(decode(&page.jpeg)));
            }
            _ => (self.picture, self.coming) = (None, None),
        }
        if page.is_none() {
            self.typed = TextEdit::new("");
            self.secret = SecretInput::empty();
        }
        self.page = page;
    }

    pub(super) fn leave_page(&mut self) {
        self.send("page cancel");
        self.turn_to(None);
    }

    fn type_it(&mut self, secret: bool) {
        let typed = if secret {
            let typed = self.secret.expose_secret(str::to_owned);
            self.secret = SecretInput::empty();
            typed
        } else {
            let typed = self.typed.text.to_owned();
            self.typed = TextEdit::new("");
            typed
        };
        if typed.is_empty() {
            self.send("page key Enter");
        } else {
            self.send(format!("page type {typed}"));
        }
    }
}

fn decode(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut have) = (0u32, 0);
    for c in text.bytes() {
        let six = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => break,
        };
        bits = bits << 6 | u32::from(six);
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
        }
    }
    out
}

pub(super) fn list(s: &Remote, w: f32, h: f32) -> El {
    let back = row().w(w).h(52.0).items_center().justify_between().child(title("Accounts")).child(glyph(
        s, "done",
        "Done",
        &icons::CLOSE,
        (52.0, 52.0),
        |s, _| (s.choosing, s.leaving) = (false, String::new()),
    ));
    let mut page = col().w(w).h(h).gap(26.0).child(back);
    for (slug, name, logo) in [("x", "X", &icons::X), ("ig", "Instagram", &icons::INSTAGRAM)] {
        let mut group = col().w(w).radius(26.0).continuous_corners().fill(card()).padding(8.0).gap(4.0);
        for account in s.status.accounts.iter().filter(|a| a.source == slug) {
            group = group.child(person(s, slug, account, w - 16.0));
        }
        // The Mac lays the page out to fit here, so a tap lands where it looks like it will.
        let (pw, ph) = page_size(w, h);
        group = group.child(
            press(format!("add {slug}"), "Add account", move |s, _| {
                s.leaving.clear();
                s.send(format!("signin {slug} {pw} {ph}"));
            })
            .size(w - 16.0, 54.0)
            .radius(19.0)
            .press_fill(raised())
            .child(
                row()
                    .w(w - 48.0)
                    .items_center()
                    .gap(12.0)
                    .child(icon(&icons::PLUS, 18.0).color(dim()))
                    .child(label("Add account", dim())),
            ),
        );
        let top = row()
            .pl(8.0)
            .items_center()
            .gap(8.0)
            .child(icon(logo, 18.0).color(ink()))
            .child(label(name, ink()));
        page = page.child(col().gap(10.0).child(top).child(group));
    }
    page.child(rune::spacer()).child(plain("address", "Computer address", (w, 54.0), false, |s, _| {
        s.typed = TextEdit::new(saved_address().unwrap_or_default());
        (s.asking, s.choosing) = (true, false);
    }))
}

/// One account: tap to use it, tap twice on the right to sign it out.
fn person(s: &Remote, slug: &str, account: &Account, w: f32) -> El {
    let id = format!("{slug}:{}", account.dir);
    let (choose, leave) = (id.clone(), id.clone());
    let sure = s.leaving == id;
    let side = if sure { 104.0 } else { 54.0 };
    let tick: El = if account.on {
        icon(&icons::CHECK, 18.0).color(green())
    } else {
        el().size(18.0, 18.0)
    };
    let main = press(format!("use {id}"), account.name.clone(), move |s, _| {
        s.leaving.clear();
        for account in &mut s.status.accounts {
            let (source, dir) = choose.split_once(':').unwrap_or_default();
            if account.source == source {
                account.on = account.dir == dir;
            }
        }
        s.send(format!("use:{choose}"));
    })
    .size(w - side - 4.0, 54.0)
    .radius(19.0)
    .fill(if account.on { raised() } else { card() })
    .child(
        row()
            .w(w - side - 36.0)
            .items_center()
            .gap(12.0)
            .child(tick)
            .child(label(account.name.clone(), ink()).truncate()),
    );
    let mut out = press(format!("leave {id}"), if sure { "Really sign out" } else { "Sign out" }, move |s, _| {
        if s.leaving == leave {
            s.leaving.clear();
            s.send(format!("signout:{leave}"));
        } else {
            s.leaving.clone_from(&leave);
        }
    })
    .size(side, 54.0)
    .radius(19.0)
    .fill(if sure { red() } else { card() });
    out = out.child(if sure { small("Sign out?", ink()) } else { icon(&icons::SIGN_OUT, 19.0).color(dim()) });
    row().gap(4.0).child(main).child(out)
}

fn field(e: El, w: f32) -> El {
    e.color(ink())
        .w(w)
        .h(54.0)
        .px(16.0)
        .py(15.0)
        .radius(19.0)
        .fill(raised())
}

pub(super) fn address(s: &Remote, w: f32, h: f32) -> El {
    let save = |s: &mut Remote| {
        let address = s.typed.text.trim().to_owned();
        if !address.is_empty() {
            save_address(&address);
            s.typed = TextEdit::new("");
            s.connect(address);
        }
    };
    let words = col()
        .items_center()
        .gap(8.0)
        .child(title("Find the computer"))
        .child(centred(body("Type its address from the Tailscale app. You only do this once.", dim()), w - 40.0));
    let input = field(text_input(&s.typed, TextStyle::new(17.0, 500.0)).single_line(), w)
        .on_edit(|s: &mut Remote| &mut s.typed)
        .key("where")
        .label("Computer address")
        .placeholder("100.x.y.z", dim())
        .on_submit(move |s: &mut Remote, _: &mut Tx| save(s));
    col()
        .w(w)
        .h(h)
        .items_center()
        .pt(h * 0.1)
        .gap(26.0)
        .child(icon(&icons::DESKTOP, 56.0).color(ink()))
        .child(words)
        .child(
            col()
                .gap(GAP)
                .child(input)
                .child(plain("connect", "Connect", (w, 54.0), true, move |s, _| save(s))),
        )
}

fn page_size(w: f32, h: f32) -> (u32, u32) {
    (w as u32, (h - 2.0 * (54.0 + GAP)) as u32)
}

pub(super) fn sign_in(s: &Remote, page: &Page, w: f32, h: f32, keyboard: f32) -> El {
    let (pw, ph) = page_size(w, h);
    let (pw, ph) = (pw as f32, ph as f32);
    let secret = page.field == "secret";
    let mut sheet = el()
        .key("page")
        .role("button")
        .label("Sign-in page")
        .size(pw, ph)
        .radius(22.0)
        .clip_rounded(22.0)
        .fill(card())
        .on_drag(|s: &mut Remote, d: &mut Drag, _: &mut Tx| {
            let (x, y) = (d.x, d.y);
            match d.phase {
                Phase::Down => d.data = 0.0,
                Phase::Move if d.dy.abs() > 8.0 => {
                    let by = (d.data - d.dy).round();
                    if by != 0.0 {
                        d.data = d.dy;
                        s.send(format!("page wheel {x:.0} {y:.0} {by}"));
                    }
                }
                Phase::Up if !d.cancelled && d.dx.abs() < 10.0 && d.dy.abs() < 10.0 => {
                    s.send(format!("page tap {x:.0} {y:.0}"));
                }
                _ => {}
            }
        })
        .touch_drags_at_once();
    sheet = match &s.picture {
        Some(picture) => sheet.pixels_fit(picture.pixels(), SurfaceFit::Fill),
        None => sheet.center().child(centred(
            body(if page.failed.is_empty() { "Opening the sign-in page" } else { &page.failed }, ink()),
            pw - 60.0,
        )),
    };
    let style = TextStyle::new(17.0, 500.0);
    let input = if secret {
        secret_input(&s.secret, style).on_secret_edit(|s: &mut Remote| &mut s.secret)
    } else {
        text_input(&s.typed, style).single_line().on_edit(|s: &mut Remote| &mut s.typed)
    };
    let input = field(input, w - 96.0 - GAP)
        .key(if secret { "secret" } else { "typed" })
        .label("Type here")
        .placeholder(if secret { "Password" } else { "Tap a box above, then type" }, dim())
        .on_submit(move |s: &mut Remote, _: &mut Tx| s.type_it(secret));
    let side = 72.0;
    let key = |name: &'static str, key: &'static str, i| {
        glyph(s, key, name, i, (side, 54.0), move |s, _| s.send(format!("page key {key}")))
    };
    // The picture keeps its size and slides up behind the keyboard.
    col().w(w).h(h).clip_rounded(0.0).child(
        col()
            .gap(GAP)
            .mt(-keyboard)
            .child(sheet)
            .child(
                row()
                    .gap(GAP)
                    .child(input)
                    .child(plain("put", "Type it", (96.0, 54.0), true, move |s, _| s.type_it(secret))),
            )
            .child(
                row()
                    .gap(GAP)
                    .child(plain("cancel", "Cancel", (w - (side + GAP) * 2.0, 54.0), false, |s, _| s.leave_page()))
                    .child(key("Delete", "Backspace", &icons::DELETE))
                    .child(key("Enter", "Enter", &icons::ENTER)),
            ),
    )
}
