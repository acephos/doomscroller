//! Zero-overhead frame-timing and startup-mark recorder activated only when `DOOM_FRAME_LOG` is set.

use rune::{App, FrameOutcome};
use std::cell::RefCell;
use std::io::{BufWriter, Write};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

static START_CLOCK: OnceLock<(Instant, u128)> = OnceLock::new();

pub fn init() {
    if std::env::var_os("DOOM_FRAME_LOG").is_some() {
        let _ = start_clock();
    }
}

fn start_clock() -> (Instant, u128) {
    *START_CLOCK.get_or_init(|| {
        let inst = Instant::now();
        let wall = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        (inst, wall)
    })
}

pub fn attach<S: 'static>(app: App<S>) -> App<S> {
    let Some(path) = std::env::var_os("DOOM_FRAME_LOG") else {
        return app;
    };
    let (t0, t0_wall) = start_clock();
    let encoded = Rc::new(RefCell::new(
        Vec::<(u128, u64, u8, u32, u32)>::with_capacity(8192),
    ));
    let presented = Rc::new(RefCell::new(Vec::<(u128, u64, u8)>::with_capacity(8192)));
    let enc_cb = encoded.clone();
    let pres_cb = presented.clone();
    app.on_frame_encoded(move |e| {
        let dt = e.at().saturating_duration_since(t0);
        let code = match e.outcome() {
            FrameOutcome::Drawn => b'D',
            FrameOutcome::Unchanged => b'U',
            FrameOutcome::Skipped => b'S',
            _ => b'?',
        };
        let up = (e.update_ms().unwrap_or(0.0) * 1000.0) as u32;
        let en = (e.encode_ms().unwrap_or(0.0) * 1000.0) as u32;
        enc_cb
            .borrow_mut()
            .push((t0_wall + dt.as_nanos(), dt.as_micros() as u64, code, up, en));
    })
    .on_frame_presented(move |p| match p.presented_at() {
        Some(at) => {
            let dt = at.saturating_duration_since(t0);
            pres_cb
                .borrow_mut()
                .push((t0_wall + dt.as_nanos(), dt.as_micros() as u64, 1));
        }
        None => {
            let dt = Instant::now().saturating_duration_since(t0);
            pres_cb
                .borrow_mut()
                .push((t0_wall + dt.as_nanos(), dt.as_micros() as u64, 0));
        }
    })
    .on_display_close(move || {
        if let Ok(file) = std::fs::File::create(&path) {
            let mut out = BufWriter::new(file);
            let _ = writeln!(out, "START {t0_wall}");
            for (wall, mono, code, up, en) in encoded.borrow().iter() {
                let _ = writeln!(out, "E {wall} {mono} {} {up} {en}", *code as char);
            }
            for (wall, mono, ok) in presented.borrow().iter() {
                let _ = writeln!(out, "P {wall} {mono} {ok}");
            }
            for (name, at) in rune::marks::marks() {
                let ms = at.saturating_duration_since(t0).as_secs_f64() * 1000.0;
                let _ = writeln!(out, "M {name} {ms:.3}");
            }
            let _ = out.flush();
        }
    })
}
