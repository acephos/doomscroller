//! A fullscreen doomscroller for X and Instagram.
//!
//! `doom` opens it, `doom remote` serves the phone remote, and `doom next` (or any other command
//! in [`app::Doom::command`]) controls the one that is open.

#![forbid(unsafe_code)]

mod accounts;
mod app;
mod bench_log;
#[path = "../phone/src/burst.rs"]
mod burst;
mod engine;
mod feed;
#[allow(dead_code)]
#[path = "../phone/src/icons.rs"]
mod icons;
mod remote;
mod share;
mod signin;
mod sound;
mod stage;

use std::path::PathBuf;
use std::process::ExitCode;

pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("DOOM_DATA") {
        return dir.into();
    }
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share/doomscroller")
}

fn main() -> ExitCode {
    bench_log::init();
    match std::env::args().nth(1).as_deref() {
        // Already running, usually parked: show it. Otherwise start.
        None => {
            if remote::send("open").is_err() {
                app::run(false);
            }
            ExitCode::SUCCESS
        }
        Some("--parked") => {
            if remote::send("status").is_err() {
                app::run(true);
            }
            ExitCode::SUCCESS
        }
        Some("remote") => match remote::serve() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("The remote can't start: {e}");
                ExitCode::FAILURE
            }
        },
        Some("help" | "-h" | "--help") => {
            println!(
                "doom            open\ndoom --parked   start out of sight, ready to open instantly\ndoom remote     serve the phone remote\n\
                 doom COMMAND    control the open one: x ig switch next prev auto faster slower\n\
                 \u{20}               pause mute louder quieter vol:0-100 refresh status quit (hide) exit"
            );
            ExitCode::SUCCESS
        }
        Some(command) => match remote::send(command) {
            Ok(status) => {
                println!("{status}");
                ExitCode::SUCCESS
            }
            Err(_) => {
                eprintln!("The doomscroller isn't open.");
                ExitCode::FAILURE
            }
        },
    }
}
