//! Fullscreen doomscroller for X and Instagram (`doom`, `doom --parked`, `doom remote`, `doom CMD`).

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
    std::env::var_os("DOOM_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share/doomscroller"))
}

fn main() -> ExitCode {
    bench_log::init();
    match std::env::args().nth(1).as_deref() {
        None => {
            if remote::send("open").is_err() { app::run(false); }
            ExitCode::SUCCESS
        }
        Some("--parked") => {
            if remote::send("status").is_err() { app::run(true); }
            ExitCode::SUCCESS
        }
        Some("remote") => remote::serve().map_or_else(|e| { eprintln!("The remote can't start: {e}"); ExitCode::FAILURE }, |()| ExitCode::SUCCESS),
        Some("help" | "-h" | "--help") => {
            println!("doom            open\ndoom --parked   start parked\ndoom remote     serve phone remote\ndoom COMMAND    x ig switch next prev auto faster slower pause mute louder quieter vol:0-100 refresh status quit exit");
            ExitCode::SUCCESS
        }
        Some(cmd) => match remote::send(cmd) {
            Ok(s) => { println!("{s}"); ExitCode::SUCCESS }
            Err(_) => { eprintln!("The doomscroller isn't open."); ExitCode::FAILURE }
        },
    }
}
