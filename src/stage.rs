//! Brings the app to the monitor or puts it away. It stays running on a workspace of its own with
//! its last frame drawn, so opening is one workspace switch, which Hyprland does without animating
//! (moving the window instead would fade it in).

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

/// Also named in ~/.config/hypr/hyprland.lua, which opens the window there. A name, because Omarchy
/// renumbers high workspace numbers when the config reloads.
const OURS: &str = "name:doom";
const HOME: &str = "1";

pub fn show() {
    focus(OURS);
}

pub fn hide() {
    focus(HOME);
}

fn focus(workspace: &str) {
    if std::env::var_os("DOOM_OFFLINE").is_some() {
        return;
    }
    tell(&format!(
        "dispatch hl.dsp.focus({{ workspace = \"{workspace}\" }})"
    ));
}

/// One request on Hyprland's own socket: well under a millisecond, where `hyprctl` is a process.
fn tell(request: &str) {
    let (Some(dir), Some(instance)) = (
        std::env::var_os("XDG_RUNTIME_DIR"),
        std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE"),
    ) else {
        return;
    };
    let path = PathBuf::from(dir)
        .join("hypr")
        .join(instance)
        .join(".socket.sock");
    let Ok(mut stream) = UnixStream::connect(path) else {
        return;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let mut reply = String::new();
    if stream.write_all(request.as_bytes()).is_ok() {
        let _ = stream.read_to_string(&mut reply);
    }
    if !reply.split_whitespace().all(|word| word == "ok") {
        eprintln!("Hyprland refused to switch workspace: {reply}");
    }
}
