<div align="center">

# Architecture & contracts

[Processes](#process-boundaries) · [Wire protocols](#wire-protocols) · [Taps](#the-phone-shows-a-tap-before-the-computer-has-it) · [Volume](#volume-srcsoundrs) · [Accounts](#accounts-and-leaving) · [Feeds](#feed--x-thread-extraction-srcfeedrs) · [Rendering](#rendering--rune-patch) · [Send to T3](#send-to-t3-contract-srcsharers) · [Variables](#environment-variables)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/doom-tap-dark.svg">
  <img src="assets/doom-tap-light.svg" width="760" alt="From the phone over Wi-Fi to doom-remote, to the window on the monitor, and what is really on the screen back to the phone">
</picture>

</div>

Non-obvious protocols, parser behaviour, and runtime contracts across the desktop app (`src/`), the phones' server (`remote/`), Android remote (`phone/src/`), and `~/Projects/social-finds`.

## Process boundaries

- **`doom --parked` (`doom.service`):** Rune GPU display window parked on Hyprland workspace `doom`. Serves `$DOOM_DATA/doom.sock`. Uses `src/stage.rs` to switch Hyprland workspaces directly over Hyprland's Unix socket (`< 1 ms`).
- **`doom-remote` (`remote/`, in [Blood](https://github.com/anomalyco/blood); `doom-remote.service`):** Binds Tailscale IPv4 `:7666`. Relays phones to `doom.sock`, has a page for browsers and serves `~/.local/share/doomscroller/doom.apk` on HTTP `GET`. One thread, one `epoll`; asleep it waits for `doom.sock` to appear with `inotify`, so it uses no processor time at rest. What it shares with apportd's server is `lane/blood/`.
- **`doom signin` (`src/signin.rs`):** the sign-in page in a hidden Chromium. `doom-remote` starts it with `systemd-run --user --scope`, outside its own memory limit, and passes lines and pictures on. When its stdin closes it ends and deletes its browser folder.
- **Engine (`src/engine.rs`):** Replays the site's own feed request over HTTPS with the cookies and template saved in `api-<source>-<dir>.json` (mode `0600`). Replies and comments run on their own threads, so a loading feed never holds them up. On `429` a site is left alone for 15 minutes. Chromium (`doom-engine` class, workspace `doom-engine`, CDP) starts only to capture a session, for site actions, or when a replay fails, then closes.
- **Instagram requests:** Only `PolarisClipsTab*` requests (by `X-FB-Friendly-Name`) count as Reels. Every body on the Reels page names `ClipsTab` in `__crn`, including Home's and the ads'.
- **Comments:** `/api/v1/media/<pk>/comments/` and `.../<comment>/child_comments/`, 15 at a time through `min_id`. Monitor and phone show them as nested threads; `comments`/`thread`, `dive` and `back` move between levels.
- **Loading ahead:** resting on a post for a second fetches its replies, one post at a time and never while scrolling. `"ahead": false` in `settings.json` turns it off; every fetch is a request from the owner's account.
- **Site actions:** Instagram presses go through `/p/<id>/`. The `/reels/` page holds about 15 reels and rebuilds itself several times while it loads, so a press there can be lost or hit the wrong reel. A press counts once Instagram has answered its request (`NET`); it is repeated, up to twice, only if no request went out. X's count once the button shows them.
- **The post in hand:** On X exactly one post is in hand, the one under `reading_line`, and it is tinted on the monitor. The phone shows it and every command acts on it. `next` and `prev` move one post at a time (`step_post`).

## Wire protocols

- **Unix socket (`doom.sock`):** one newline-terminated command (up to 16 KiB) → one JSON `Status` line. After `follow` the connection stays: as many commands as come go in, and every new `Status` comes out. `doom-remote` holds one of these for each phone, so nothing polls.
- **The line to the phone (`lane/`, `<tailscale-ip>:7666`, TCP and UDP):** made for Wi-Fi that loses packets. Every message is numbered and goes over TCP; one that fits in a datagram also goes as one, again and again until the other side has said it has it (the phone's first after 15 ms). The first copy counts, each message happens once and in order, also across a new connection. The head of `lane/src/lib.rs` has the format. The phones' side is that crate, the computer's side `lane/blood/`; apportd uses both.
  - Phone → computer, one command per message — `status`, `open`, `quit`, `exit`, `names`, `x`, `ig`, `switch`, `next`, `prev`, `auto`, `faster`, `slower`, `pause`, `mute`, `louder`, `quieter`, `vol:<0-100>`, `sound` (re-read the speaker), `refresh`, `pull:<px>` (stretches the top of the feed; 0 lets go), `lean:<px>` (on Instagram: the picture follows the finger; 0 puts it back, and so does a connection that ends), `by-<px>`, `hold`, `fling<px>` (a finger on the pad on X), `scrub:<secs>` and `seek:<secs>` (the video on screen, roughly and exactly), `thread`, `thread:<id>`, `view`, `view:<id>`, `beside:<id>` (its media, past the video already playing), `<act>:<id>`, `share {"id":"...","prompt":"..."}`, `account ...`, `signin <site> <w> <h> [name]` (opens the sign-in page, with the name filled in), `page ...`, `link:<n>:<url>` (a reel or post shared from the phone), `near` (wants the neighbours below), `mark:<phone>:<n>`.
  - Computer → phone: what changed in the `Status`, under short names (`Told` in `remote/state.blood`, `Heard::apply` in `phone/src/net.rs`), or the sign-in page: `{"g": page}` (`null`: none is open, also said to every phone that joins) and its JPEG frames.

## The phone shows a tap before the computer has it

- **Marks:** each command that changes the state is followed by `mark:<phone>:<n>`. The desktop puts the highest mark it reached in its `Status`. Until that has caught up, the phone shows its own guess and lets no older state undo it; after 3 seconds without news it shows what the computer says. A command whose outcome the phone guesses must go through `Remote::act`, or the screen flickers back.
- **Neighbours:** the `Status` carries the two reels before, the three after, and where the other site is, so `next`, `prev`, `x` and `ig` have their post at once.
- **One place for "where are we":** `Doom::place()` is the reel a slide under way is going to. The list reports its offset only after the next layout: use `offset()`, never `pos` alone, to decide anything in the frame that moved it, and tell `pos` where the feed will be when it jumps (`switch`, `settle`).
- **A slide ends before something covers the feed** (`settle`), and a feed that rests between two reels goes to the nearest (`off_place`).

## Volume (`src/sound.rs`)

`vol:` moves the system's default output over an open connection to the sound server (PulseAudio's protocol, which PipeWire speaks), so it follows whichever speaker is in use; `wpctl` is what is left when that fails. One thread does it and keeps only the newest target. `mute` is the app's own and leaves other sounds alone. `DOOM_OFFLINE=1` moves only the number. The Rune patch delivers Android's volume buttons as `Function(23)` and `Function(24)`.

## Accounts and leaving

- **Shared links:** the phone sends `link:<n>:<url>` again every 4 seconds until the status says `heard == n`, so the desktop must ignore a number it already has. Doom fetches that one post, puts it right after the one on screen and lands on it; the feed goes on from there. An Instagram app link carries a token that names who shared it (`ig_sharer` in `src/engine.rs`). If that account is signed in, Doom switches to it; if not, the status says `wants: "ig <name>"` and the phone opens the sign-in page. X links don't say, so they use the account that is on.
- **Sign-in (`src/signin.rs`):** pictures come from `Page.startScreencast`. Don't use `Page.captureScreenshot` there: in a window on a hidden workspace it waits for a frame that never comes once nothing on the page moves.
- **Names:** `names` makes the engine open each account with no handle or picture once and read `Source::whoami`. Pictures live in `$DOOM_DATA/faces/`, shown small at the bottom right of the monitor.
- **Folders:** signing out deletes a browser folder no account uses; `doom-remote` sweeps leftovers at its start. Each folder's cache is capped at 50 MB.
- **`quit` vs `exit`:** `quit` parks the window (the phone's *Background*), `exit` ends the process (*Quit*). While it is gone `doom-remote` answers from disk (`remote/asleep.blood`) and `open` starts it again.

## Feed & X thread extraction (`src/feed.rs`)

- **X timelines:** Reads both migrated (`/details/full_text`, `/counts/*`, `/perspective/*`, `/core/user_results/*`, `media_entities2`, `note_tweet`) and `legacy` fields. Drops `promotedMetadata`, strips `@handle` reply prefixes via `display_text_range`, and expands `t.co` URLs into `links` and `preview.url`.
- **X cards & notes:** `card()` parses `poll*` (2–4 choices + `end_datetime_utc`), `unified_card`, and classic link cards. `context` reads `/birdwatch_pivot/note/summary/text` minus bare `t.co` tokens.
- **X threads (`thread()`):** Reads `threaded_conversation*` and `tweet_result_by_rest_id` from the post's page: plain JSON in a script since 2026-12-30, JSON inside escaped JS strings (decoding `\x3C`) before; both are read. A page with neither says so in the journal. Full X Article `plain_text` arrives in a separate `ArticleByTweetId` payload without `legacy`/`core`; `thread()` merges the longest article text by `rest_id` so opened threads show the entire article.
- **Instagram Reels:** Picks the sharpest H.264 MP4 fitting `1080` px width. *Interested* saves the reel; *Not interested* persists author hiding locally in `$DOOM_DATA/hidden.json` (Instagram web exposes no native *Not interested* endpoint).

## Rendering & Rune patch

- Feed and thread overlays use Rune `virtual_rows`; `hold_images()` retains 2 posts behind / 6 ahead (on-disk cache pruned at 150 MiB).
- `direct_videos()` keeps one active hardware-decoded `Player` (after `GPU_READY` for zero-copy DMABUF) plus one preloaded lookahead player, dropping stale players on a background thread.
- **`layer-effects` is required** on monitor and phone: without that Rune feature anything that fades or turns is drawn over a scrap of another picture.
- **Sound and picture:** the Rune fork makes the player act on GStreamer's `buffering` messages. When the network runs dry both wait until a quarter of the queue is in hand; left playing, the sound dropped out and the picture ran on alone. `fdkaacdec` saves 18 MB over Chrome's `avdec_aac` but plays about 45 ms later; `RUNE_SOUND_OFFSET_MS=30` in `doom.service` (positive = sound earlier) brings it back in step.
- Rune comes from the `doom` branch of [acephos/rune](https://github.com/acephos/rune), Anomaly's Rune with five changes. One sets `ascii_fast_path: false` in `rune-text`'s shaper to eliminate 50 ms mid-scroll ASCII-table build stalls on short captions (cutting worst-case frame gaps to 25 ms).

## Send to T3 contract (`src/share.rs`)

1. Writes `$DOOM_FINDS/finds/<source>-<id>/post.json` containing `{"link", "post", "above", "replies"}`: up to 4 posts it answers, oldest first (for a comment, its reel), and up to 20 replies. Both come from the open thread, or from what was loaded ahead while the owner rested on the post. When the phone opens its sheet for a reply on X, the posts above it are fetched.
2. Has `finds prep <name>` (the library's program, `$DOOM_FINDS_TOOL`) make the find's card at once, beside Doom and not as part of it (`systemd-run`): pictures read, speech written down, links looked up, without a model.
3. Runs `$DOOM_T3 thread start --title "@<handle>: <blurb>" --provider <harness> --model <model> --option <id>=<effort> $DOOM_FINDS -`, piping either the owner's prompt or a one-line request, and reads the thread's id from its first line.
4. Has `finds started <name> <thread>` put the chat in the group `Social Finds`. The chat gets the card with its first message, and its first answer is filed as a note in the library, which also names the chat.

**Claude's own door.** When T3 lists a provider `finds` with the picked Claude model and effort, a pick of `claudeAgent` goes to that provider. It is the same Claude on the same account, started through the library's `finds-claude` (`tool/claude.blood`): a small prompt and three tools that only read for the first answer, the whole Claude from the next message on. The menu does not show it. Without it, or when it is not ready, the post goes to `claudeAgent` as before.

**What the phone can pick.** `t3` (sent on connecting and when the sheet opens) is answered by `doom-remote` (`remote/menu.blood`) with `{"m": {"h": [[harness, name, [[model, name, usual effort, [[effort, label]]]]]], "u": [harness, model, effort]}}`. The list comes from the files T3 Code keeps for its own menu, `$T3CODE_HOME/caches/*.json`: harnesses that are on and signed in, without old models. T3 doesn't promise their form; when they can't be read, the sheet has no menu and posts go to Gemini Helium. The last pick is in `$DOOM_DATA/t3.json`.

**One order.** `draft {"id", "pick"}` has the window start `t3` ahead of time: it takes 1.6 s to get going, then waits for its message on stdin, and without one it ends and starts nothing. `draft` alone, three minutes, or another post let it go. `share {"id", "prompt", "n", "pick"}` sends; `n` is the phone's name for the order. The state then carries `ordered: [n, worked, "ENVIRONMENT/THREAD"]` (`u` in `DOOM2`) and the post its `chat` (`c`). The phone opens `https://app.t3.codes/threads/ENVIRONMENT/THREAD`, the address T3's own "Copy link" gives and its Android app claims, unless the owner has left the sheet by then.

## Environment variables

| Variable | Default | Effect |
| :--- | :--- | :--- |
| `DOOM_DATA` | `~/.local/share/doomscroller` | Runtime state, socket, caches, `phone.keystore`, `doom.apk` |
| `DOOM_PORT` | `7666` | TCP and UDP port for `doom-remote` |
| `DOOM_BIND` | the Tailscale address | Address for `doom-remote`, for tests |
| `DOOM_APP` | `~/.local/bin/doom` | The `doom` that `doom-remote` opens the sign-in page with |
| `DOOM_OFFLINE` | unset | Disables Chromium spawning and Hyprland workspace switching |
| `DOOM_APP_ID` | `doomscroller` | Wayland `app_id` |
| `DOOM_FINDS` | `~/Projects/social-finds` | Target project for *Send to T3* |
| `DOOM_FINDS_TOOL` | `~/.local/bin/finds` | Prepares a find for its chat; without it the chat finds out more by itself |
| `DOOM_T3` | `~/.local/bin/t3` | `t3` CLI executable |
| `T3CODE_HOME` | `~/.t3` | Where T3 Code keeps its models and its environment id |
| `DOOM_FRAME_LOG` | unset | JSONL frame-timing log path |
