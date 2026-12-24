//! Remote design system: palette, typography, spring motion, and shared primitives.

use super::*;
use rune::{Align, Beat, Easing, Icon, Sequence, Spring, Transition, icon};

pub const GAP: f32 = 10.0;
pub const EDGE: f32 = 16.0;
pub const TIME_W: f32 = 44.0;
pub const MOVE: Spring = Spring::new(0.34, 0.12);
const POP: Spring = Spring::new(0.3, 0.35);

pub fn ink() -> Color { Color::srgb(0xf5f5f7) }
pub fn dim() -> Color { Color::srgb(0x98989f) }
pub fn card() -> Color { Color::srgb(0x141416) }
pub fn raised() -> Color { Color::srgb(0x1f1f23) }
pub fn black() -> Color { Color::srgb(0) }
pub fn red() -> Color { Color::srgb(0xff3b5f) }
pub fn green() -> Color { Color::srgb(0x32d583) }
pub fn blue() -> Color { Color::srgb(0x5eb0ff) }
pub fn teal() -> Color { Color::srgb(0x3dd6d0) }
pub fn violet() -> Color { Color::srgb(0xb48cff) }
pub fn orange() -> Color { Color::srgb(0xffa23a) }
pub fn accent(src: &str) -> Color { if src == "ig" { Color::srgb(0xe1306c) } else { Color::srgb(0x4a5568) } }

pub fn title(t: impl Into<String>) -> El { text(t.into()).font(TextStyle::new(26.0, 700.0).lh(32.0)).color(ink()) }
pub fn heading(t: impl Into<String>) -> El { text(t.into()).font(TextStyle::new(21.0, 600.0).lh(27.0)).color(ink()) }
pub fn body(t: impl Into<String>, c: Color) -> El { text(t.into()).font(TextStyle::new(16.0, 500.0).lh(23.0)).color(c) }
pub fn label(t: impl Into<String>, c: Color) -> El { text(t.into()).font(TextStyle::new(15.0, 600.0).lh(20.0)).color(c).motion(MOVE) }
pub fn static_label(t: impl Into<String>, c: Color) -> El { text(t.into()).font(TextStyle::new(15.0, 600.0).lh(20.0)).color(c) }
pub fn small(t: impl Into<String>, c: Color) -> El { text(t.into()).font(TextStyle::new(13.0, 600.0).lh(17.0)).color(c).motion(MOVE) }
pub fn centred(t: El, w: f32) -> El { t.w(w).wrap().align(Align::Center) }

pub fn press(key: impl Into<String>, name: impl Into<String>, f: impl Fn(&mut Remote, &mut Tx) + 'static) -> El { press_on(key, name, f) }

/// [`press`] for another app's state: apps holding this one share its look.
pub fn press_on<S: 'static>(key: impl Into<String>, name: impl Into<String>, f: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    el().key(key.into()).role("button").label(name.into()).center().continuous_corners()
        .press_scale(0.94).press_motion(Spring::new(0.14, 0.0), POP).motion(MOVE)
        .on_press(move |s: &mut S, tx: &mut Tx| { tx.haptic(Haptic::Impact(ImpactStrength::Light)); f(s, tx); })
}

pub fn surface(e: El, fill: Color) -> El { e.fill(fill).press_fill(fill.mix(Color::srgb(0x2c2c31), 0.7)) }

static HOP: [Beat; 4] = [Beat::new(0.0).scale(0.6), Beat::new(0.14).scale(1.28).easing(Easing::EASE_OUT), Beat::new(0.27).scale(0.94), Beat::new(0.38).scale(1.0)];
static RING: [Beat; 2] = [Beat::new(0.0).scale(0.35).opacity(0.9), Beat::new(0.5).scale(1.0).opacity(0.0).easing(Easing::EASE_OUT)];
static TURN: [Beat; 2] = [Beat::new(0.0), Beat::new(0.8).rotate(std::f32::consts::TAU)];
static BREATH: [Beat; 3] = [Beat::new(0.0).scale(0.92).opacity(0.45), Beat::new(1.6).scale(1.1).opacity(0.9), Beat::new(3.2).scale(0.92).opacity(0.45)];

fn on_fill(c: Color) -> Color { if c == red() { ink() } else { black() } }

pub fn hop(s: &Remote, cmd: &str, i: &'static Icon, size: f32, c: Color) -> El { hop_n(s.taps(cmd), cmd, i, size, c) }

/// [`hop`] after `taps` presses.
pub fn hop_n(taps: u32, cmd: &str, i: &'static Icon, size: f32, c: Color) -> El {
    let shown = icon(i, size).color(c).key(format!("{cmd}{taps}"));
    if taps > 0 { shown.sequence(Sequence::new(&HOP)) } else { shown }
}

pub fn turning(i: &'static Icon, size: f32, c: Color) -> El {
    icon(i, size).color(c).key("turning").sequence(Sequence::new(&TURN).repeating())
}

pub struct Deed { pub command: &'static str, pub name: &'static str, pub off: &'static Icon, pub lit: &'static Icon, pub on: bool, pub color: Color }

fn mark(s: &Remote, d: &Deed, size: f32) -> El {
    let (ink_on, taps) = (on_fill(d.color), s.taps(d.command));
    let shown = hop(s, d.command, if d.on { d.lit } else { d.off }, size, if d.on { ink_on } else { ink() });
    let mut h = el().size(size, size);
    if d.on && taps > 0 {
        let ring = size * 2.6;
        let at = (size - ring) / 2.0;
        h = h.child(el().key(format!("ring{taps}")).size(ring, ring).radius(ring / 2.0).border(2.5, ink_on).absolute(at, at).sequence(Sequence::new(&RING)));
    }
    h.child(shown.absolute(0.0, 0.0))
}

pub fn deed(s: &Remote, d: &Deed, w: f32, h: f32) -> El {
    let cmd = d.command;
    surface(press(cmd, d.name, move |s, tx| if cmd == "share" { s.draft() } else { s.tap(cmd, tx) }), if d.on { d.color } else { raised() })
        .size(w, h).radius(24.0)
        .child(col().items_center().gap(8.0).child(mark(s, d, 26.0)).child(small(d.name, if d.on { on_fill(d.color) } else { dim() })))
}

pub fn wide(s: &Remote, d: &Deed, w: f32, h: f32) -> El {
    let cmd = d.command;
    surface(press(cmd, d.name, move |s, tx| if cmd == "share" { s.draft() } else { s.tap(cmd, tx) }), if d.on { d.color } else { raised() })
        .size(w, h).radius(20.0)
        .child(row().items_center().gap(9.0).child(mark(s, d, 20.0)).child(label(d.name, if d.on { on_fill(d.color) } else { ink() })))
}

pub fn glyph(s: &Remote, key: &'static str, name: &str, i: &'static Icon, size: (f32, f32), f: impl Fn(&mut Remote, &mut Tx) + 'static) -> El {
    glyph_on(s.taps(key), key, name, i, size, f)
}

/// [`glyph`] for another app's state, after `taps` presses.
pub fn glyph_on<S: 'static>(taps: u32, key: &'static str, name: &str, i: &'static Icon, (w, h): (f32, f32), f: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    surface(press_on(key, name, f), raised()).size(w, h).radius(h.min(40.0) / 2.0).child(hop_n(taps, key, i, 20.0, ink()))
}

pub fn plain(key: impl Into<String>, name: &str, size: (f32, f32), strong: bool, f: impl Fn(&mut Remote, &mut Tx) + 'static) -> El {
    plain_on(key, name, size, strong, f)
}

/// [`plain`] for another app's state.
pub fn plain_on<S: 'static>(key: impl Into<String>, name: &str, (w, h): (f32, f32), strong: bool, f: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    let (fill, tint) = if strong { (ink(), black()) } else { (raised(), ink()) };
    surface(press_on(key, name, f), fill).size(w, h).radius(h * 0.36).child(label(name, tint))
}

/// Two choices side by side. When a half is too narrow for "Instagram" next to its logo,
/// both halves show just their logos.
pub fn switch(w: f32, h: f32, options: [(&'static str, &'static str, &'static Icon); 2], chosen: usize) -> El {
    let part = (w - 8.0) / 2.0;
    let named = part >= 120.0;
    let thumb = el().key("thumb").size(part, h - 8.0).radius((h - 8.0) / 2.0).continuous_corners().fill(ink())
        .absolute(4.0, 4.0).offset(part * chosen as f32, 0.0).offset_motion(MOVE);
    let mut bar = el().key("switch").size(w, h).radius(h / 2.0).fill(raised()).child(thumb);
    for (i, (cmd, name, logo)) in options.into_iter().enumerate() {
        let tint = if i == chosen { black() } else { dim() };
        bar = bar.child(press(cmd, name, move |s, tx| s.tap(cmd, tx)).size(part, h - 8.0).absolute(4.0 + part * i as f32, 4.0)
            .child(row().items_center().gap(8.0)
                .child(icon(logo, if named { 18.0 } else { 22.0 }).color(tint).motion(MOVE))
                .children(named.then(|| label(name, tint)))));
    }
    bar
}

/// One of a few words, side by side.
pub fn choose(key: &'static str, (w, h): (f32, f32), names: &[String], chosen: Option<usize>, f: impl Fn(&mut Remote, usize) + Clone + 'static) -> El {
    let part = (w - 8.0) / names.len().max(1) as f32;
    let mut bar = el().key(key).size(w, h).radius(h * 0.36).continuous_corners().fill(card());
    if let Some(at) = chosen {
        bar = bar.child(el().key("thumb").size(part, h - 8.0).radius((h - 8.0) * 0.36).continuous_corners().fill(ink())
            .absolute(4.0, 4.0).offset(part * at as f32, 0.0).offset_motion(MOVE));
    }
    for (i, name) in names.iter().enumerate() {
        let (f, tint) = (f.clone(), if chosen == Some(i) { black() } else { dim() });
        bar = bar.child(press(format!("{key} {name}"), name.clone(), move |s, _| f(s, i)).size(part, h - 8.0).absolute(4.0 + part * i as f32, 4.0)
            .child(if part < 84.0 { small(name.clone(), tint) } else { label(name.clone(), tint) }));
    }
    bar
}

pub fn orb(key: &str, name: &str, i: &'static Icon, c: Color, f: impl Fn(&mut Remote, &mut Tx) + 'static) -> El {
    let (sz, glow) = (112.0, 260.0);
    let at = (sz - glow) / 2.0;
    el().size(sz, sz)
        .child(el().key("glow").size(glow, glow).radius(glow / 2.0).absolute(at, at)
            .radial_gradient([0.5, 0.5], glow / 2.0, [(0.0, c.alpha(0.55)), (1.0, c.alpha(0.0))]).sequence(Sequence::new(&BREATH).repeating()))
        .child(surface(press(key, name, f), ink()).size(sz, sz).radius(sz / 2.0).absolute(0.0, 0.0).child(icon(i, 40.0).color(black())))
}

/// What was there goes at once, so old and new are never drawn over each other.
pub fn replace(enter: Transition, spring: Spring) -> Transition {
    Transition::asymmetric(enter.combined(Transition::opacity()), Transition::identity()).springs(rune::SpringPair::new(spring, Spring::NONE))
}

pub fn screen(key: &str, e: El) -> El {
    e.key(key.to_owned()).transition(replace(Transition::offset(0.0, 14.0), Spring::new(0.2, 0.0)))
}
