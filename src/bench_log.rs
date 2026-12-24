//! Zero-overhead frame-timing and startup-mark recorder activated only when `DOOM_FRAME_LOG` is set.

use rune::{App, FrameOutcome};
use std::cell::RefCell;
use std::io::{BufWriter, Write};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

static START: OnceLock<(Instant, u128)> = OnceLock::new();

pub fn init() { if std::env::var_os("DOOM_FRAME_LOG").is_some() { let _ = clock(); } }
fn clock() -> (Instant, u128) {
    *START.get_or_init(|| (Instant::now(), SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos())))
}

pub fn attach<S: 'static>(app: App<S>) -> App<S> {
    let Some(path) = std::env::var_os("DOOM_FRAME_LOG") else { return app };
    let (t0, t0_wall) = clock();
    let enc = Rc::new(RefCell::new(Vec::<(u128, u64, u8, u32, u32)>::with_capacity(8192)));
    let pres = Rc::new(RefCell::new(Vec::<(u128, u64, u8)>::with_capacity(8192)));
    let (e_cb, p_cb) = (enc.clone(), pres.clone());
    app.on_frame_encoded(move |e| {
        let dt = e.at().saturating_duration_since(t0);
        let code = match e.outcome() { FrameOutcome::Drawn => b'D', FrameOutcome::Unchanged => b'U', FrameOutcome::Skipped => b'S', _ => b'?' };
        e_cb.borrow_mut().push((t0_wall + dt.as_nanos(), dt.as_micros() as u64, code, (e.update_ms().unwrap_or(0.0) * 1000.0) as u32, (e.encode_ms().unwrap_or(0.0) * 1000.0) as u32));
    })
    .on_frame_presented(move |p| {
        let (at, ok) = match p.presented_at() { Some(at) => (at, 1), None => (Instant::now(), 0) };
        let dt = at.saturating_duration_since(t0);
        p_cb.borrow_mut().push((t0_wall + dt.as_nanos(), dt.as_micros() as u64, ok));
    })
    .on_display_close(move || {
        let Ok(file) = std::fs::File::create(&path) else { return };
        let mut out = BufWriter::new(file);
        let _ = writeln!(out, "START {t0_wall}");
        for (w, m, c, u, e) in enc.borrow().iter() { let _ = writeln!(out, "E {w} {m} {} {u} {e}", *c as char); }
        for (w, m, ok) in pres.borrow().iter() { let _ = writeln!(out, "P {w} {m} {ok}"); }
        for (name, at) in rune::marks::marks() { let _ = writeln!(out, "M {name} {:.3}", at.saturating_duration_since(t0).as_secs_f64() * 1000.0); }
        let _ = out.flush();
    })
}
