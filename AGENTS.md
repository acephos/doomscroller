# AGENTS.md

## Context pointers

- **Wire protocols, X/IG parser quirks, `Send to T3` schema, `DOOM_*` env vars:** read [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md).
- **Frame-pacing baseline, memory profile, benchmark scripts:** read [`bench/RESULTS.md`](bench/RESULTS.md).
- **What a `Send to T3` chat does, and the program that prepares its find:** read `~/Projects/social-finds/AGENTS.md` and its `tool/`.

## Build, test, deploy

Send builds, tests and `whisper-cli` through `duo run` from the repo root: it picks the computer with room, sends the repo and `../rune-doom`, and sets its own `CARGO_TARGET_DIR`. Local builds share `CARGO_TARGET_DIR=~/Projects/.doom-target`.

```bash
duo run -- cargo test
duo run --on omace -- env PROBE=/path/to/samples cargo test real_pages -- --ignored --nocapture
duo run -m 5 --get bin/doom -- bench/build.sh release
duo run -m 2 --get bin/doom-remote -- remote/build.sh   # tests, then builds
remote/try.py bin/doom-remote                           # a pretend window and pretend phones; cuts, rubbish, restarts
(cd phone && duo run -- cargo build)
phone/build.sh && cp -f ~/.local/share/doomscroller/doom.apk phone/doom.apk
deploy/install.sh && systemctl --user is-active doom doom-remote
```

## Working rules

- **Desktop safety:** `src/main.rs` enforces `#![forbid(unsafe_code)]`; keep all desktop code safe Rust.
- **The phones' server (`remote/`, `lane/blood/`):** Blood without `std.Unsafe`. `lane/blood/` is also compiled into apportd's server, so run that project's tests after a change there.
- **Off-screen visual tests:** run test instances with `DOOM_OFFLINE=1 DOOM_APP_ID=doomtest DOOM_DATA=/tmp/... DOOM_PORT=<alt>` on an agent workspace (`hypruse launch`). `DOOM_OFFLINE=1` suppresses Chromium and Hyprland workspace switches; overriding `DOOM_APP_ID` avoids the user's fullscreen window rule.
- **Isolated share & action tests:** test `src/share.rs` with `DOOM_FINDS=/tmp/...` and a mock `DOOM_T3` script; exercise live site actions only against offline fixtures or explicit test accounts.
- **Shared phone/desktop modules:** `phone/src/icons.rs`, `phone/src/burst.rs` and `phone/src/link.rs` (reads shared links) are compiled into both crates via `#[path]`. Include `fill="currentColor"` on every Phosphor `<path>` (omitting it renders solid black in Rune) and mark desktop-only icons `#[allow(dead_code)]`.
- **Rune fork:** both crates depend on `../rune-doom` (`deploy/rune.sh`), the `doom` branch of github.com/acephos/rune. Commit any change to `../rune-doom` there, push it, and update the commit in `deploy/rune.sh`.
- **Phone code is also a library:** apportd (github.com/acephos/apportd) compiles `phone/` in as its Doom page and uses `lane/` with `default-features = false`. Keep its public API working: `Remote::{attach, follow, begin, move_to, online, is_open, source}` (apportd uses `follow`: the address is its, so Doom never asks for one or saves it), the `leading` and `shown` fields, `page`, `poll`, `on_key`, `use_folder`, `open_shared`, and the `ui::*_on` helpers. Rune hands Doom's handlers their part of apportd's state (`rune::set_parts`), so handlers stay typed on `Remote`.
- **Send to T3 model:** the owner picks harness, model and effort on the phone. Never send a post to another model than the picked one: refuse, and say so. Gemini Helium (`antigravity`, `thought_level=high`) is only the first pick. `~/Projects/social-finds/tool/card.blood` and `prep.blood` read `post.json`: change them together.
- **Public repo hygiene:** keep Tailscale IPs, cookies, accounts, and keystores in `$DOOM_DATA` outside git. Keep `phone/doom.apk` rebuilt with `phone/build.sh` whenever `phone/` changes, and preserve single-commit history on `main` unless asked otherwise.
