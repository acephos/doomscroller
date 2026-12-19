//! The burst that answers a press, as on Instagram: the sign pops up big and tilting, throws off
//! small copies of itself, then floats away. The phone and the monitor both use it.

use rune::{Beat, Color, Easing, El, Icon, Sequence, el, icon};

/// How long it lasts, in seconds.
pub const LASTS: f64 = 1.25;

const fn float(k: f32) -> [Beat; 7] {
    [
        Beat::new(0.0).scale(0.0).rotate(-0.5).opacity(0.0),
        Beat::new(0.2).scale(1.22).rotate(0.16).easing(Easing::EASE_OUT),
        Beat::new(0.34).scale(0.92).rotate(-0.09),
        Beat::new(0.46).scale(1.0).rotate(0.0),
        Beat::new(0.72).scale(1.0).rotate(0.0),
        Beat::new(0.98).scale(0.94).rotate(-0.12).translate(8.0 * k, -90.0 * k).easing(Easing::EASE_IN),
        Beat::new(1.2)
            .scale(0.5)
            .rotate(0.18)
            .translate(-6.0 * k, -260.0 * k)
            .opacity(0.0)
            .easing(Easing::EASE_IN),
    ]
}

const fn spark(x: f32, y: f32, k: f32) -> [Beat; 4] {
    let (x, y) = (x * k, y * k);
    [
        Beat::new(0.0).scale(0.0).opacity(0.0),
        Beat::new(0.14).scale(0.4).opacity(1.0).translate(x * 24.0, y * 24.0),
        Beat::new(0.5).scale(1.0).opacity(1.0).translate(x * 118.0, y * 118.0).easing(Easing::EASE_OUT),
        Beat::new(0.85).scale(0.1).opacity(0.0).translate(x * 148.0, y * 148.0 + 26.0 * k),
    ]
}

const fn sparks(k: f32) -> [[Beat; 4]; 8] {
    [
        spark(0.969, 0.247, k),
        spark(0.51, 0.86, k),
        spark(-0.247, 0.969, k),
        spark(-0.86, 0.51, k),
        spark(-0.969, -0.247, k),
        spark(-0.51, -0.86, k),
        spark(0.247, -0.969, k),
        spark(0.86, -0.51, k),
    ]
}

/// The phone's size, and the monitor's, where everything travels further.
static FLOAT: [[Beat; 7]; 2] = [float(1.0), float(2.7)];
static SPARKS: [[[Beat; 4]; 8]; 2] = [sparks(1.0), sparks(2.7)];

/// `size` across, centred in an area of `w` by `h`. `n` must differ from the burst before.
pub fn burst(sign: &'static Icon, color: Color, n: u32, size: f32, (w, h): (f32, f32)) -> El {
    let middle = |d: f32| ((w - d) / 2.0, (h - d) / 2.0);
    let small = size * 0.2;
    let far = usize::from(size > 200.0);
    let sparks = SPARKS[far].iter().enumerate().map(|(i, beats)| {
        let (x, y) = middle(small);
        icon(sign, small)
            .key(format!("spark{n}.{i}"))
            .color(color)
            .absolute(x, y)
            .sequence(Sequence::new(beats))
    });
    let (x, y) = middle(size);
    el().key(format!("burst{n}"))
        .size(w, h)
        .absolute(0.0, 0.0)
        .inert()
        .children(sparks)
        .child(
            icon(sign, size)
                .key(format!("sign{n}"))
                .color(color)
                .absolute(x, y)
                .sequence(Sequence::new(&FLOAT[far])),
        )
}
