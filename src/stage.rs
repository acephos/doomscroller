//! Hyprland workspace switching directly over Hyprland's Unix socket (< 1 ms).

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

pub fn show() { focus("name:doom"); }
pub fn hide() { focus("1"); }

fn focus(ws: &str) {
    if std::env::var_os("DOOM_OFFLINE").is_some() { return; }
    let (Some(dir), Some(sig)) = (std::env::var_os("XDG_RUNTIME_DIR"), std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")) else { return };
    let Ok(mut s) = UnixStream::connect(PathBuf::from(dir).join("hypr").join(sig).join(".socket.sock")) else { return };
    let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
    let req = format!("dispatch hl.dsp.focus({{ workspace = \"{ws}\" }})");
    let mut reply = String::new();
    if s.write_all(req.as_bytes()).is_ok() { let _ = s.read_to_string(&mut reply); }
    if !reply.split_whitespace().all(|w| w == "ok") { eprintln!("Hyprland refused to switch workspace: {reply}"); }
}
