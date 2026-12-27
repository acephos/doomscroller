<div align="center">

# Doomscroller

**X and Instagram, full screen on a tall monitor, with your phone as the remote.**

No browser, no sidebar, nothing to click. Lean back and scroll.<br>
Made with [Rune](https://github.com/anomalyco/rune) and [Blood](https://github.com/anomalyco/blood).

[What it does](#what-it-does) · [How it answers](#how-it-answers) · [What it costs](#what-it-costs) · [Install](#install) · [Architecture](docs/ARCHITECTURE.md)

<img src="docs/assets/doomscroller.webp" width="400" alt="An X feed scrolls by itself, then two reels fill the screen, then the feed again. The posts are made up">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/doom-stats-dark.svg">
  <img src="docs/assets/doom-stats-light.svg" width="760" alt="0.16 s to the first picture, 0.6 % of a core while it waits, 0.03 ms from a tap to the window, 142 KB for the phones' server">
</picture>

</div>

## What it does

<table>
<tr><td><b>On the monitor</b></td><td>Posts with photos, polls, quotes, articles and notes, threads and comments, and reels that play in hardware. It waits on a hidden workspace and is there the moment you ask.</td></tr>
<tr><td><b>In your hand</b></td><td>Next, previous, auto scroll, like, repost, follow, comments, volume, and scrubbing through a video.</td></tr>
<tr><td><b>Shared to it</b></td><td>Send a reel or a post from the Instagram or X app to Doom. It opens on the monitor, and your feed goes on after it.</td></tr>
<tr><td><b>Several accounts</b></td><td>Sign in from the phone, on the site's own page, and switch between them.</td></tr>
<tr><td><b>Send to T3</b></td><td>A post worth a closer look goes to <a href="https://t3.codes">T3 Code</a> with its replies. The model you pick watches the video, checks the claims and the repositories, and tells you what it found.</td></tr>
</table>

Feeds, threads and comments load over HTTPS with your own session. Chromium starts only to sign in, to capture that session and to press a button on the site, and closes again.

## How it answers

A tap shows on the phone at once, before the computer has answered. The line between them is made for Wi-Fi that loses packets: every message goes over TCP
and UDP together, the first copy counts, and each happens once and in order.

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/doom-tap-dark.svg">
  <img src="docs/assets/doom-tap-light.svg" width="760" alt="From the phone over your Wi-Fi to doom-remote, one thread that sleeps, in 0.03 ms to the window on the monitor, and what is really on the screen back to the phone">
</picture>
</div>

## What it costs

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/doom-memory-dark.svg">
  <img src="docs/assets/doom-memory-light.svg" width="760" alt="Memory of the window in megabytes, where it began and now: waiting 150 and 70, X scrolling 165 and 87, Instagram playing 180 and 75">
</picture>
</div>

| The window | Waiting | X, scrolling by itself | Instagram, playing |
|:---|---:|---:|---:|
| Memory | 70 MB | 87 MB | 75 MB |
| Processor, of one core | 0.6 % | 44 % | 26 % |
| Pictures a second | | 67 | 32, for reels of 30 |

| The phones' server | |
|:---|---:|
| Memory | 0.3 MB |
| Processor at rest | 0.01 % |
| Size of the program | 142 KB |
| A tap, from the phone's socket to the window's | 0.031 ms; a bare copy takes 0.027 |

<sub>Measured on 24 December 2026 on a Mac mini from 2014, with two cores and an Intel Iris 5100 held at 700 MHz, at 1080 × 1920; the size on the 27th.
[How it is measured](bench/measure.sh), and [where it began](bench/RESULTS.md).</sub>

## Install

You need Rust, [Blood](https://github.com/anomalyco/blood), `/usr/lib/chromium/chromium`, [Hyprland](https://hypr.land) and [Tailscale](https://tailscale.com); the `t3` command for *Send to T3*.

```bash
deploy/rune.sh          # clone Rune (fork acephos/rune, branch doom) at the pinned commit
bench/build.sh release  # build ./bin/doom
remote/build.sh         # build ./bin/doom-remote
deploy/install.sh       # install both into ~/.local/bin + systemd user services
```

Two rules for Hyprland, in `~/.config/hypr/hyprland.lua`:

```lua
o.window("doomscroller", { workspace = "name:doom silent", fullscreen = true, no_anim = true })
o.window("doom-engine",  { workspace = "name:doom-engine silent", no_anim = true })
```

### The remote

1. Turn on Tailscale on the phone.
2. Install [`phone/doom.apk`](https://github.com/acephos/doomscroller/raw/main/phone/doom.apk), or build it with `phone/build.sh`. A tablet works the same way.
3. Enter the computer's Tailscale address, once.

> [!TIP]
> Tap the computer in the Tailscale app's list to see its address. The one at the top of that app is the phone's own.

The volume slider and the phone's own volume buttons turn the computer's speaker up and down. `doom help` lists what works from a terminal.

How the parts talk to each other is in [Architecture](docs/ARCHITECTURE.md); [AGENTS.md](AGENTS.md) is for agents that work on it.

## Made with Blood and Rune

`doom-remote`, the server between phone and monitor, is written in **[Blood](https://github.com/anomalyco/blood)**, [Anomaly](https://github.com/anomalyco)'s systems language: one thread, asleep until something happens, without
unsafe code. The window and the app are Rust, drawn by **[Rune](https://github.com/anomalyco/rune)**, Anomaly's interface framework, in
[our fork](https://github.com/acephos/rune/tree/doom) with a few changes. Thank you to the people who make both.

## Its neighbours

- [apportd](https://github.com/acephos/apportd) has this remote inside, next to buttons for the rest of the desk.
- [Wall](https://github.com/acephos/wall) is the living picture underneath.

## Credits

- [Blood](https://github.com/anomalyco/blood) and [Rune](https://github.com/anomalyco/rune), by Anomaly
- [Open Runde](https://github.com/lauridskern/open-runde), [SIL Open Font License](phone/fonts/OFL.txt)
- [Phosphor Icons](https://phosphoricons.com), MIT
- Photos in the made-up posts: Unsplash, by way of [Lorem Picsum](https://picsum.photos)

[MIT](LICENSE). The font and the icons keep their own licenses.
