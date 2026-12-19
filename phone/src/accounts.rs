//! Choosing between accounts, and signing in to another one.

use super::*;
use rune::{SurfaceFit, secret_input, text_input};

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

fn label(t: impl Into<String>, size: f32, weight: f32, color: Color) -> El {
    text(t.into()).font(TextStyle::new(size, weight)).color(color)
}

/// A button that does more than send one fixed command.
fn act(
    key: impl Into<String>,
    name: &str,
    (w, h): (f32, f32),
    on: bool,
    f: impl Fn(&mut Remote, &mut Tx) + 'static,
) -> El {
    let (fill, ink) = if on {
        (white(), Color::srgb(0))
    } else {
        (Color::srgb(0x1c1c1e), white())
    };
    el().key(key.into())
        .role("button")
        .label(name.to_owned())
        .size(w, h)
        .center()
        .radius(16.0)
        .fill(fill)
        .press_fill(Color::srgb(0x6a6a6e))
        .on_press(move |s: &mut Remote, tx: &mut Tx| {
            tx.haptic(Haptic::Impact(ImpactStrength::Light));
            f(s, tx);
        })
        .child(label(name, 16.0, 600.0, ink))
}

pub(super) fn list(s: &Remote, w: f32, h: f32) -> El {
    let mut page = col().w(w).h(h).gap(GAP);
    for (slug, name) in [("x", "X"), ("ig", "Instagram")] {
        page = page.child(el().pt(14.0).child(label(name, 22.0, 650.0, white())));
        for account in s.status.accounts.iter().filter(|a| a.source == slug) {
            let id = format!("{slug}:{}", account.dir);
            let (choose, leave) = (id.clone(), id.clone());
            let sure = s.leaving == id;
            page = page.child(
                row()
                    .gap(GAP)
                    .child(act(format!("use {id}"), &account.name, (w - GAP - 110.0, 58.0), account.on, move |s, _| {
                        s.leaving.clear();
                        s.send(format!("use:{choose}"));
                    }))
                    .child(act(
                        format!("leave {id}"),
                        if sure { "Really?" } else { "Sign out" },
                        (110.0, 58.0),
                        false,
                        move |s, _| {
                            if s.leaving == leave {
                                s.leaving.clear();
                                s.send(format!("signout:{leave}"));
                            } else {
                                s.leaving.clone_from(&leave);
                            }
                        },
                    )),
            );
        }
        // The Mac lays the page out to fit here, so a tap lands where it looks like it will.
        let (pw, ph) = page_size(w, h);
        page = page.child(act(format!("add {slug}"), "Add account", (w, 58.0), false, move |s, _| {
            s.leaving.clear();
            s.send(format!("signin {slug} {pw} {ph}"));
        }));
    }
    let move_on = act("address", "Computer address", (w, 58.0), false, |s, _| {
        s.typed = TextEdit::new(saved_address().unwrap_or_default());
        (s.asking, s.choosing) = (true, false);
    });
    page.child(rune::spacer()).child(move_on).child(act("done", "Done", (w, 58.0), false, |s, _| {
        (s.choosing, s.leaving) = (false, String::new());
    }))
}

pub(super) fn address(s: &Remote, w: f32) -> El {
    let save = |s: &mut Remote| {
        let address = s.typed.text.trim().to_owned();
        if !address.is_empty() {
            save_address(&address);
            s.typed = TextEdit::new("");
            s.connect(address);
        }
    };
    col()
        .w(w)
        .gap(GAP * 2.0)
        .pt(60.0)
        .child(label("Where is the computer?", 24.0, 650.0, white()))
        .child(
            label("Type its Tailscale name or address, as the Tailscale app shows it.", 16.0, 400.0, dim())
                .w(w)
                .wrap(),
        )
        .child(
            text_input(&s.typed, TextStyle::new(17.0, 400.0))
                .single_line()
                .on_edit(|s: &mut Remote| &mut s.typed)
                .key("where")
                .label("Computer address")
                .placeholder("100.x.y.z", dim())
                .color(white())
                .w(w)
                .h(52.0)
                .padding(14.0)
                .radius(14.0)
                .fill(Color::srgb(0x1c1c1e))
                .on_submit(move |s: &mut Remote, _: &mut Tx| save(s)),
        )
        .child(act("connect", "Connect", (w, 58.0), true, move |s, _| save(s)))
}

fn page_size(w: f32, h: f32) -> (u32, u32) {
    (w as u32, (h - 2.0 * (52.0 + GAP)) as u32)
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
        .radius(12.0)
        .fill(Color::srgb(0x111113))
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
        None => sheet.center().child(label(
            if page.failed.is_empty() { "Opening the sign-in page" } else { &page.failed },
            17.0,
            500.0,
            white(),
        )),
    };
    let style = TextStyle::new(17.0, 400.0);
    let field = if secret {
        secret_input(&s.secret, style).on_secret_edit(|s: &mut Remote| &mut s.secret)
    } else {
        text_input(&s.typed, style).single_line().on_edit(|s: &mut Remote| &mut s.typed)
    };
    let field = field
        .key(if secret { "secret" } else { "typed" })
        .label("Type here")
        .placeholder(if secret { "Password" } else { "Tap a box above, then type here" }, dim())
        .color(white())
        .w(w - 90.0 - GAP)
        .h(52.0)
        .padding(14.0)
        .radius(14.0)
        .fill(Color::srgb(0x1c1c1e))
        .on_submit(move |s: &mut Remote, _: &mut Tx| s.type_it(secret));
    let quarter = (w - GAP * 2.0) / 3.0;
    let key = |name: &'static str, key: &'static str| {
        act(key, name, (quarter, 52.0), false, move |s, _| s.send(format!("page key {key}")))
    };
    // The picture keeps its size and slides up behind the keyboard.
    col()
        .w(w)
        .h(h)
        .clip_rounded(0.0)
        .child(
            col()
                .gap(GAP)
                .mt(-keyboard)
                .child(sheet)
                .child(
                    row()
                        .gap(GAP)
                        .child(field)
                        .child(act("put", "Type it", (90.0, 52.0), true, move |s, _| s.type_it(secret))),
                )
                .child(
                    row()
                        .gap(GAP)
                        .child(act("cancel", "Cancel", (quarter, 52.0), false, |s, _| s.leave_page()))
                        .child(key("Delete", "Backspace"))
                        .child(key("Enter", "Enter")),
                ),
        )
}
