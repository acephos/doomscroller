# AGENTS.md

## Context pointers

- **Wire protocols, X/IG parser quirks, `Send to T3` schema, `DOOM_*` env vars:** read [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md).
- **Frame-pacing baseline, memory profile, benchmark scripts:** read [`bench/RESULTS.md`](bench/RESULTS.md).
- **Incoming `Send to T3` thread behaviour & media script:** read `~/Projects/social-finds/AGENTS.md`.

## Build, test, deploy

Share `CARGO_TARGET_DIR=~/Projects/.doom-target` across builds. Run heavy Rust builds and `whisper-cli` sequentially on this 2-core host.

```bash
CARGO_TARGET_DIR=~/Projects/.doom-target cargo test
PROBE=/path/to/samples CARGO_TARGET_DIR=~/Projects/.doom-target cargo test real_pages -- --ignored --nocapture
bench/build.sh release
(cd phone && CARGO_TARGET_DIR=~/Projects/.doom-target cargo build)
phone/build.sh && cp -f ~/.local/share/doomscroller/doom.apk phone/doom.apk
deploy/install.sh && systemctl --user is-active doom doom-remote
```

## Working rules

- **Desktop safety:** `src/main.rs` enforces `#![forbid(unsafe_code)]`; keep all desktop code safe Rust.
- **Off-screen visual tests:** run test instances with `DOOM_OFFLINE=1 DOOM_APP_ID=doomtest DOOM_DATA=/tmp/... DOOM_PORT=<alt>` on an agent workspace (`hypruse launch`). `DOOM_OFFLINE=1` suppresses Chromium and Hyprland workspace switches; overriding `DOOM_APP_ID` avoids the user's fullscreen window rule.
- **Isolated share & action tests:** test `src/share.rs` with `DOOM_FINDS=/tmp/...` and a mock `DOOM_T3` script; exercise live site actions only against offline fixtures or explicit test accounts.
- **Shared phone/desktop modules:** `phone/src/icons.rs` and `phone/src/burst.rs` are compiled into both crates via `#[path]`. Include `fill="currentColor"` on every Phosphor `<path>` (omitting it renders solid black in Rune) and mark desktop-only icons `#[allow(dead_code)]`.
- **Rune patch:** both crates depend on `../rune-doom` (`deploy/rune.sh`). Record any change to `../rune-doom` in `deploy/rune.patch`.
- **Send to T3 model pin:** keep `src/share.rs` pinned to `--provider antigravity --model gemini-helium --option thought_level=high` and keep `post.json` compatible with `~/Projects/social-finds/media.sh`.
- **Public repo hygiene:** keep Tailscale IPs, cookies, accounts, and keystores in `$DOOM_DATA` outside git. Keep `phone/doom.apk` rebuilt with `phone/build.sh` whenever `phone/` changes, and preserve single-commit history on `main` unless asked otherwise.
