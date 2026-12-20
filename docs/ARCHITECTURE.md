# Architecture & Contracts

Non-obvious protocols, parser behaviour, and runtime contracts across the desktop app (`src/`), Android remote (`phone/src/`), and `~/Projects/social-finds`.

## Process boundaries

- **`doom --parked` (`doom.service`):** Rune GPU display window parked on Hyprland workspace `doom`. Serves `$DOOM_DATA/doom.sock`. Uses `src/stage.rs` to switch Hyprland workspaces directly over Hyprland's Unix socket (`< 1 ms`).
- **`doom remote` (`doom-remote.service`, `MemoryMax=64M`):** Binds Tailscale IPv4 `:7666`. Relays TCP remote clients to `doom.sock` and serves `~/.local/share/doomscroller/doom.apk` on HTTP `GET`.
- **Engine (`src/engine.rs`):** Replays the site's own feed request over HTTPS with the cookies and template saved in `api-<source>-<dir>.json` (mode `0600`). Replies and comments run on their own threads, so a loading feed never holds them up. On `429` a site is left alone for 15 minutes. Chromium (`doom-engine` class, workspace `doom-engine`, CDP) starts only to capture a session, for site actions, or when a replay fails, then closes.
- **Instagram requests:** Only `PolarisClipsTab*` requests (by `X-FB-Friendly-Name`) count as Reels. Every body on the Reels page names `ClipsTab` in `__crn`, including Home's and the ads'.
- **Comments:** `/api/v1/media/<pk>/comments/` and `.../<comment>/child_comments/`, 15 at a time through `min_id`. Monitor and phone show them as nested threads; `comments`/`thread`, `dive` and `back` move between levels.
- **Loading ahead:** resting on a post for a second fetches its replies, one post at a time and never while scrolling. `"ahead": false` in `settings.json` turns it off; every fetch is a request from the owner's account.
- **Site actions:** Instagram presses go through `/p/<id>/`. The `/reels/` page holds about 15 reels and rebuilds itself several times while it loads, so a press there can be lost or hit the wrong reel. A press counts once Instagram has answered its request (`NET`); it is repeated, up to twice, only if no request went out. X's count once the button shows them.
- **The post in hand:** On X exactly one post is in hand, the one under `reading_line`, and it is tinted on the monitor. The phone shows it and every command acts on it. `next` and `prev` move one post at a time (`step_post`).

## Wire protocols

- **Unix socket (`$DOOM_DATA/doom.sock`):** Single newline-terminated UTF-8 command (up to 16 KiB) → single JSON `Status` line.
- **Tailscale TCP (`<tailscale-ip>:7666`):** Persistent `TCP_NODELAY` stream.
  - Client → server: one command per line — `status`, `open`, `quit`, `exit`, `names`, `x`, `ig`, `switch`, `next`, `prev`, `auto`, `faster`, `slower`, `pause`, `mute`, `louder`, `quieter`, `vol:<0-100>`, `sound` (re-read the speaker), `refresh`, `pull:<px>` (stretches the top of the feed; 0 lets go), `by-<px>`, `hold`, `fling<px>` (a finger on the pad; not answered), `scrub:<secs>` and `seek:<secs>` (the video on screen, roughly and exactly), `thread`, `thread:<id>`, `view`, `view:<id>`, `beside:<id>` (its media, past the video already playing), `<act>:<id>`, `share {"id":"...","prompt":"..."}`, `account ...`, `page ...`.
  - Server → client: pushes a `Status` JSON line on state changes, or `{"page": ...}` JPEG frames during live remote sign-in (`src/signin.rs`).

## Volume (`src/sound.rs`)

`vol:` moves the system's default PipeWire output through `wpctl`, so it follows whichever speaker is in use. One thread runs `wpctl` and keeps only the newest target. `mute` is the app's own and leaves other sounds alone. `DOOM_OFFLINE=1` moves only the number. The Rune patch delivers Android's volume buttons as `Function(23)` and `Function(24)`.

## Accounts and leaving

- **Sign-in (`src/signin.rs`):** pictures come from `Page.startScreencast`. Don't use `Page.captureScreenshot` there: in a window on a hidden workspace it waits for a frame that never comes once nothing on the page moves.
- **Names:** `names` makes the engine open each account with no handle or picture once and read `Source::whoami`. Pictures live in `$DOOM_DATA/faces/`, shown small at the bottom right of the monitor.
- **Folders:** signing out deletes a browser folder no account uses; `doom remote` sweeps leftovers at its start. Each folder's cache is capped at 50 MB.
- **`quit` vs `exit`:** `quit` parks the window (the phone's *Background*), `exit` ends the process (*Quit*). While it is gone `doom remote` answers from disk (`app::asleep`) and `open` starts it again.

## Feed & X thread extraction (`src/feed.rs`)

- **X timelines:** Reads both migrated (`/details/full_text`, `/counts/*`, `/perspective/*`, `/core/user_results/*`, `media_entities2`, `note_tweet`) and `legacy` fields. Drops `promotedMetadata`, strips `@handle` reply prefixes via `display_text_range`, and expands `t.co` URLs into `links` and `preview.url`.
- **X cards & notes:** `card()` parses `poll*` (2–4 choices + `end_datetime_utc`), `unified_card`, and classic link cards. `context` reads `/birdwatch_pivot/note/summary/text` minus bare `t.co` tokens.
- **X threads (`thread()`):** Extracts JSON embedded in escaped JS strings (`threaded_conversation` and `tweet_result_by_rest_id`, decoding `\x3C`). Full X Article `plain_text` arrives in a separate `ArticleByTweetId` payload without `legacy`/`core`; `thread()` merges the longest article text by `rest_id` so opened threads show the entire article.
- **Instagram Reels:** Picks the sharpest H.264 MP4 fitting `1080` px width. *Interested* saves the reel; *Not interested* persists author hiding locally in `$DOOM_DATA/hidden.json` (Instagram web exposes no native *Not interested* endpoint).

## Rendering & Rune patch

- Feed and thread overlays use Rune `virtual_rows`; `hold_images()` retains 2 posts behind / 6 ahead (on-disk cache pruned at 150 MiB).
- `direct_videos()` keeps one active hardware-decoded `Player` (after `GPU_READY` for zero-copy DMABUF) plus one preloaded lookahead player, dropping stale players on a background thread.
- **`layer-effects` is required** on monitor and phone: without that Rune feature anything that fades or turns is drawn over a scrap of another picture.
- **Sound and picture:** the patch makes the player act on GStreamer's `buffering` messages. When the network runs dry both wait until a quarter of the queue is in hand; left playing, the sound dropped out and the picture ran on alone. `fdkaacdec` saves 18 MB over Chrome's `avdec_aac` but plays about 45 ms later; `RUNE_SOUND_OFFSET_MS=30` in `doom.service` (positive = sound earlier) brings it back in step.
- [`deploy/rune.patch`](../deploy/rune.patch) sets `ascii_fast_path: false` in `rune-text`'s shaper to eliminate 50 ms mid-scroll ASCII-table build stalls on short captions (cutting worst-case frame gaps to 25 ms).

## Send to T3 contract (`src/share.rs`)

1. Writes `$DOOM_FINDS/finds/<source>-<id>/post.json` containing `{"link", "post", "replies"}` (up to 20 replies when the thread is open).
2. Runs `$DOOM_T3 thread start --title "@<handle>: <blurb>" --provider antigravity --model gemini-helium --option thought_level=high $DOOM_FINDS -`, piping either the owner's prompt or the default analysis request.
3. The spawned thread in `~/Projects/social-finds` joins group `Social Finds` (`573bf0bc-03d3-4a94-b37b-e2165e23aed3`), runs `./media.sh finds/<name>` (`ffmpeg` 3×2 contact sheets + local `whisper-cli` with `~/Storage/agent/whisper/ggml-small-q5_1.bin`), renames itself, verifies claims/repos, and replies concisely.

## Environment variables

| Variable | Default | Effect |
| :--- | :--- | :--- |
| `DOOM_DATA` | `~/.local/share/doomscroller` | Runtime state, socket, caches, `phone.keystore`, `doom.apk` |
| `DOOM_PORT` | `7666` | TCP port for `doom remote` |
| `DOOM_OFFLINE` | unset | Disables Chromium spawning and Hyprland workspace switching |
| `DOOM_APP_ID` | `doomscroller` | Wayland `app_id` |
| `DOOM_FINDS` | `~/Projects/social-finds` | Target project for *Send to T3* |
| `DOOM_T3` | `~/.local/bin/t3` | `t3` CLI executable |
| `DOOM_FRAME_LOG` | unset | JSONL frame-timing log path |
