<div align="center">

# Doomscroller

**X and Instagram, full screen on a tall monitor, with your phone as the remote.**

No browser, no sidebar, nothing to click. Lean back and scroll.<br>
Made with [Rune](https://github.com/anomalyco/rune) and [Blood](https://github.com/anomalyco/blood).

<img src="docs/assets/doomscroller.webp" width="100%" alt="An X feed and an Instagram reel on the tall monitor, and the remote on the phone. The posts are made up">

</div>

- **On the monitor:** posts with photos, polls, quotes, articles and notes, threads and comments, and reels that play in hardware. It waits on a hidden workspace and is there the moment you ask.
- **In your hand:** next, previous, auto scroll, like, repost, follow, comments, volume, and scrubbing through a video. A tap shows on the phone at once, before the computer has answered.
- **Shared to it:** send a reel or a post from the Instagram or X app to Doom. It opens on the monitor, and your feed goes on after it.
- **Several accounts:** sign in from the phone, on the site's own page, and switch between them.
- **Send to T3:** a post worth a closer look goes to [T3 Code](https://t3.codes) with its replies. The model you pick watches the video, checks the claims and the repositories, and tells you what it found.

Feeds, threads and comments load over HTTPS with your own session. Chromium starts only to sign in, to capture that session and to press a button on the site, and closes again.

## What it costs

Measured on 24 December 2026 on a Mac mini from 2014, with two cores and an Intel Iris 5100 held at 700 MHz, at 1080 × 1920:

| The window | Waiting | X, scrolling by itself | Instagram, playing |
|:---|---:|---:|---:|
| Memory | 70 MB | 87 MB | 75 MB |
| Processor, of one core | 0.6 % | 44 % | 26 % |
| Pictures a second | | 67 | 32, for reels of 30 |

From a cold start the first picture is up after 0.16 s. [How it is measured](bench/measure.sh), and [where it began](bench/RESULTS.md).

| The phones' server | |
|:---|---:|
| Memory | 0.7 MB |
| Processor at rest | 0.01 % |
| Size of the program | 240 KB |
| A tap, from the phone's socket to the window's | 0.031 ms; a bare copy takes 0.027 |

## Made with Blood and Rune

`doom-remote`, the server between phone and monitor, is written in **[Blood](https://github.com/anomalyco/blood)**, [Anomaly](https://github.com/anomalyco)'s systems language: one thread, asleep until something happens, without
unsafe code. The window and the app are Rust, drawn by **[Rune](https://github.com/anomalyco/rune)**, Anomaly's interface framework, in
[our fork](https://github.com/acephos/rune/tree/doom) with a few changes. Thank you to the people who make both.

## Install

Requires Rust, [Blood](https://github.com/anomalyco/blood), `/usr/lib/chromium/chromium`, Hyprland, and Tailscale (`t3` CLI for *Send to T3*).

```bash
deploy/rune.sh          # clone Rune (fork acephos/rune, branch doom) at the pinned commit
bench/build.sh release  # build ./bin/doom
remote/build.sh         # build ./bin/doom-remote
deploy/install.sh       # install both into ~/.local/bin + systemd user services
```

Hyprland rules (`~/.config/hypr/hyprland.lua`):

```lua
o.window("doomscroller", { workspace = "name:doom silent", fullscreen = true, no_anim = true })
o.window("doom-engine",  { workspace = "name:doom-engine silent", no_anim = true })
```

**Android remote:** turn on Tailscale, install [`phone/doom.apk`](https://github.com/acephos/doomscroller/raw/main/phone/doom.apk) (or build via `phone/build.sh`), and enter the computer's Tailscale address once (tap the computer in the Tailscale app's list; the address at the top is the phone's own). A tablet works the same way. The volume slider and the phone's own volume buttons turn the computer's speaker up and down. Share a reel or a post from the Instagram or X app to Doom and it opens on the monitor, with your feed after it. Run `doom help` for CLI commands.

How the parts talk to each other is in [Architecture](docs/ARCHITECTURE.md); [AGENTS.md](AGENTS.md) is for agents that work on it.

## Its neighbours

[apportd](https://github.com/acephos/apportd) has this remote inside, next to buttons for the rest of the desk. [Wall](https://github.com/acephos/wall) is the living picture underneath.

## Credits

- [Blood](https://github.com/anomalyco/blood) and [Rune](https://github.com/anomalyco/rune), by Anomaly
- [Open Runde](https://github.com/lauridskern/open-runde), [SIL Open Font License](phone/fonts/OFL.txt)
- [Phosphor Icons](https://phosphoricons.com), MIT
- Photos in the made-up posts: Unsplash, by way of [Lorem Picsum](https://picsum.photos)

## License

[MIT](LICENSE). The font and the icons keep their own licenses.
