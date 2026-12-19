//! The remote's look: its colours, type, motion and the few controls everything is made from.

use super::*;
use rune::{Align, Beat, Easing, Icon, Sequence, Spring, Transition, icon};

pub const GAP: f32 = 10.0;
/// Space around the whole screen.
pub const EDGE: f32 = 16.0;
/// Room for the time at either end of a timeline.
pub const TIME_W: f32 = 44.0;
const MOVE: Spring = Spring::new(0.34, 0.12);
const POP: Spring = Spring::new(0.3, 0.35);

pub fn ink() -> Color {
    Color::srgb(0xf5f5f7)
}
pub fn dim() -> Color {
    Color::srgb(0x98989f)
}
pub fn card() -> Color {
    Color::srgb(0x141416)
}
pub fn raised() -> Color {
    Color::srgb(0x1f1f23)
}
fn pressed() -> Color {
    Color::srgb(0x2c2c31)
}
pub fn black() -> Color {
    Color::srgb(0)
}

pub fn red() -> Color {
    Color::srgb(0xff3b5f)
}
pub fn green() -> Color {
    Color::srgb(0x32d583)
}
pub fn blue() -> Color {
    Color::srgb(0x5eb0ff)
}
pub fn teal() -> Color {
    Color::srgb(0x3dd6d0)
}
pub fn violet() -> Color {
    Color::srgb(0xb48cff)
}
pub fn orange() -> Color {
    Color::srgb(0xffa23a)
}

pub fn accent(source: &str) -> Color {
    if source == "ig" { Color::srgb(0xe1306c) } else { Color::srgb(0x4a5568) }
}

/// The sizes and weights in use: a title, a heading, body text, and the labels on controls.
pub fn title(t: impl Into<String>) -> El {
    text(t.into()).font(TextStyle::new(26.0, 700.0).lh(32.0)).color(ink())
}
pub fn heading(t: impl Into<String>) -> El {
    text(t.into()).font(TextStyle::new(21.0, 600.0).lh(27.0)).color(ink())
}
pub fn body(t: impl Into<String>, color: Color) -> El {
    text(t.into()).font(TextStyle::new(16.0, 500.0).lh(23.0)).color(color)
}
pub fn label(t: impl Into<String>, color: Color) -> El {
    text(t.into()).font(TextStyle::new(15.0, 600.0).lh(20.0)).color(color).motion(MOVE)
}
pub fn small(t: impl Into<String>, color: Color) -> El {
    text(t.into()).font(TextStyle::new(13.0, 600.0).lh(17.0)).color(color).motion(MOVE)
}
/// Text of several lines, centred.
pub fn centred(t: El, w: f32) -> El {
    t.w(w).wrap().align(Align::Center)
}

/// What every control does when touched: gives way, springs back, and runs `f`.
pub fn press(
    key: impl Into<String>,
    name: impl Into<String>,
    f: impl Fn(&mut Remote, &mut Tx) + 'static,
) -> El {
    el().key(key.into())
        .role("button")
        .label(name.into())
        .center()
        .continuous_corners()
        .press_scale(0.94)
        .press_motion(Spring::new(0.14, 0.0), POP)
        .motion(MOVE)
        .on_press(move |s: &mut Remote, tx: &mut Tx| {
            tx.haptic(Haptic::Impact(ImpactStrength::Light));
            f(s, tx);
        })
}

pub fn surface(e: El, fill: Color) -> El {
    e.fill(fill).press_fill(fill.mix(pressed(), 0.7))
}

static HOP: [Beat; 4] = [
    Beat::new(0.0).scale(0.6),
    Beat::new(0.14).scale(1.28).easing(Easing::EASE_OUT),
    Beat::new(0.27).scale(0.94),
    Beat::new(0.38).scale(1.0),
];
static RING: [Beat; 2] = [
    Beat::new(0.0).scale(0.35).opacity(0.9),
    Beat::new(0.5).scale(1.0).opacity(0.0).easing(Easing::EASE_OUT),
];

/// A deed's icon, with a ring that spreads and fades when a tap switches it on.
fn mark(s: &Remote, command: &str, d: &Deed, size: f32) -> El {
    let (on, ink_on) = (d.on, on_fill(d.color));
    let taps = s.taps(command);
    let shown = hop(s, command, if on { d.lit } else { d.off }, size, if on { ink_on } else { ink() });
    let mut holder = el().size(size, size);
    if on && taps > 0 {
        let ring = size * 2.6;
        let at = (size - ring) / 2.0;
        holder = holder.child(
            el().key(format!("ring{taps}"))
                .size(ring, ring)
                .radius(ring / 2.0)
                .border(2.5, ink_on)
                .absolute(at, at)
                .sequence(Sequence::new(&RING)),
        );
    }
    holder.child(shown.absolute(0.0, 0.0))
}

/// An icon that hops each time its button is tapped.
pub fn hop(s: &Remote, command: &str, i: &'static Icon, size: f32, color: Color) -> El {
    let taps = s.taps(command);
    let shown = icon(i, size).color(color).key(format!("{command}{taps}"));
    if taps > 0 { shown.sequence(Sequence::new(&HOP)) } else { shown }
}

static TURN: [Beat; 2] = [Beat::new(0.0), Beat::new(0.8).rotate(std::f32::consts::TAU)];

/// An icon that keeps turning.
pub fn turning(i: &'static Icon, size: f32, color: Color) -> El {
    icon(i, size).color(color).key("turning").sequence(Sequence::new(&TURN).repeating())
}

/// White on the red, black on the light colours.
fn on_fill(color: Color) -> Color {
    if color == red() { ink() } else { black() }
}

/// A tall button for something done to the post: an icon over its name.
pub struct Deed {
    pub command: &'static str,
    pub name: &'static str,
    pub off: &'static Icon,
    pub lit: &'static Icon,
    pub on: bool,
    pub color: Color,
}

pub fn deed(s: &Remote, d: &Deed, w: f32, h: f32) -> El {
    let command = d.command;
    let fill = if d.on { d.color } else { raised() };
    let run = move |s: &mut Remote, tx: &mut Tx| if command == "share" { s.draft() } else { s.tap(command, tx) };
    surface(press(command, d.name, run), fill)
        .size(w, h)
        .radius(24.0)
        .child(
            col()
                .items_center()
                .gap(8.0)
                .child(mark(s, command, d, 26.0))
                .child(small(d.name, if d.on { on_fill(d.color) } else { dim() })),
        )
}

/// A low button with the icon beside its name.
pub fn wide(s: &Remote, d: &Deed, w: f32, h: f32) -> El {
    let command = d.command;
    let fill = if d.on { d.color } else { raised() };
    surface(press(command, d.name, move |s, tx| s.tap(command, tx)), fill)
        .size(w, h)
        .radius(20.0)
        .child(
            row()
                .items_center()
                .gap(9.0)
                .child(mark(s, command, d, 20.0))
                .child(label(d.name, if d.on { on_fill(d.color) } else { ink() })),
        )
}

/// A round-cornered button with just an icon.
pub fn glyph(
    s: &Remote,
    key: &'static str,
    name: &str,
    i: &'static Icon,
    (w, h): (f32, f32),
    f: impl Fn(&mut Remote, &mut Tx) + 'static,
) -> El {
    surface(press(key, name, f), raised())
        .size(w, h)
        .radius(h.min(40.0) / 2.0)
        .child(hop(s, key, i, 20.0, ink()))
}

/// A plain button with a name. `strong` is for the one main thing on a screen.
pub fn plain(
    key: impl Into<String>,
    name: &str,
    (w, h): (f32, f32),
    strong: bool,
    f: impl Fn(&mut Remote, &mut Tx) + 'static,
) -> El {
    let (fill, tint) = if strong { (ink(), black()) } else { (raised(), ink()) };
    surface(press(key, name, f), fill).size(w, h).radius(h * 0.36).child(label(name, tint))
}

/// Buttons joined in one bar, with the chosen one under a thumb that slides.
pub fn switch(w: f32, h: f32, options: [(&'static str, &'static str, &'static Icon); 2], chosen: usize) -> El {
    let part = (w - 8.0) / 2.0;
    let thumb = el()
        .key("thumb")
        .size(part, h - 8.0)
        .radius((h - 8.0) / 2.0)
        .continuous_corners()
        .fill(ink())
        .absolute(4.0, 4.0)
        .offset(part * chosen as f32, 0.0)
        .offset_motion(MOVE);
    let mut bar = el().key("switch").size(w, h).radius(h / 2.0).fill(raised()).child(thumb);
    for (i, (command, name, logo)) in options.into_iter().enumerate() {
        let ink = if i == chosen { black() } else { dim() };
        bar = bar.child(
            press(command, name, move |s, tx| s.tap(command, tx))
                .size(part, h - 8.0)
                .absolute(4.0 + part * i as f32, 4.0)
                .child(
                    row()
                        .items_center()
                        .gap(8.0)
                        .child(icon(logo, 18.0).color(ink).motion(MOVE))
                        .child(label(name, ink)),
                ),
        );
    }
    bar
}

static BREATH: [Beat; 3] =
    [Beat::new(0.0).scale(0.92).opacity(0.45), Beat::new(1.6).scale(1.1).opacity(0.9), Beat::new(3.2).scale(0.92).opacity(0.45)];

/// A large round button in a glow that breathes, for the screens with one thing to do.
pub fn orb(
    key: &str,
    name: &str,
    i: &'static Icon,
    color: Color,
    f: impl Fn(&mut Remote, &mut Tx) + 'static,
) -> El {
    let (size, glow) = (112.0, 260.0);
    let at = (size - glow) / 2.0;
    el().size(size, size)
        .child(
            el().key("glow")
                .size(glow, glow)
                .radius(glow / 2.0)
                .absolute(at, at)
                .radial_gradient([0.5, 0.5], glow / 2.0, [(0.0, color.alpha(0.55)), (1.0, color.alpha(0.0))])
                .sequence(Sequence::new(&BREATH).repeating()),
        )
        .child(
            surface(press(key, name, f), ink())
                .size(size, size)
                .radius(size / 2.0)
                .absolute(0.0, 0.0)
                .child(icon(i, 40.0).color(black())),
        )
}

/// How a whole screen arrives and leaves.
pub fn screen(key: &str, e: El) -> El {
    e.key(key.to_owned()).transition(
        Transition::asymmetric(
            Transition::scale(0.97).combined(Transition::opacity()),
            Transition::opacity(),
        )
        .springs(rune::SpringPair::new(Spring::new(0.32, 0.0), Spring::new(0.16, 0.0))),
    )
}
