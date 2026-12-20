<div align="center">

<img src="docs/assets/hero.svg" alt="Doomscroller — Rust GPU vertical feed reader for X and Instagram with Android remote and Send to T3" width="100%" />

[![Rust](https://img.shields.io/badge/Rust-2024%20%C2%B7%200%25%20unsafe-f74c00?style=flat-square&logo=rust&logoColor=white)](src/main.rs)
[![Rune](https://img.shields.io/badge/UI-Rune%20(Anomaly)-5eb0ff?style=flat-square)](https://github.com/anomalyco/rune)
[![APK](https://img.shields.io/badge/Android-doom.apk%20(17%20MB)-32d583?style=flat-square&logo=android&logoColor=white)](https://github.com/acephos/doomscroller/raw/main/phone/doom.apk)
[![T3 Code](https://img.shields.io/badge/Research-Send%20to%20T3-3dd6d0?style=flat-square)](src/share.rs)

</div>

Fullscreen Rust GPU feed reader for **X** and **Instagram Reels** on a vertical Hyprland monitor — built with **[Rune](https://github.com/anomalyco/rune)**, driven from the couch by a native **Android remote** over Tailscale, and wired into **[T3 Code](https://t3.codes)** so interesting posts become verified research threads in one tap.

Feeds, X threads and Instagram comments load directly over HTTPS with the session Chromium captured once. Chromium itself only starts to capture that session and to send actions, then exits. Parked on workspace `doom`, the window wakes in `< 1 ms`.

## Send to T3

<img src="docs/assets/send-to-t3.svg" alt="Send to T3 workflow: tap Send to T3, spawn Gemini Helium thread in Social Finds, extract ffmpeg stills and local whisper.cpp transcript, verify claims and GitHub repos, notify when ready" width="100%" />

## Showcase

<table>
  <tr>
    <td align="center" width="33%"><img src="docs/assets/demo-monitor-x.png" alt="Monitor X feed with poll, photos, quote, Community Note and badges" width="100%" /><br /><sub><b>Monitor · X Feed</b> — polls, quotes, notes, badges</sub></td>
    <td align="center" width="33%"><img src="docs/assets/demo-monitor-cards.png" alt="Monitor X Article and link preview cards" width="100%" /><br /><sub><b>Monitor · Articles &amp; Previews</b> — full body in thread view</sub></td>
    <td align="center" width="33%"><img src="docs/assets/demo-monitor-ig.png" alt="Monitor fullscreen Instagram Reels" width="100%" /><br /><sub><b>Monitor · IG Reels</b> — hardware decode, fullscreen</sub></td>
  </tr>
  <tr>
    <td align="center" width="33%"><img src="docs/assets/demo-phone-x.png" alt="Android remote on X" width="100%" /><br /><sub><b>Remote · X</b> — Thread, Open, Auto scroll, double-tap burst</sub></td>
    <td align="center" width="33%"><img src="docs/assets/demo-phone-share.png" alt="Android remote Send to T3 sheet" width="100%" /><br /><sub><b>Remote · Send to T3</b> — optional prompt → Social Finds</sub></td>
    <td align="center" width="33%"><img src="docs/assets/demo-phone-ig.png" alt="Android remote on Instagram" width="100%" /><br /><sub><b>Remote · Instagram</b> — Interested, Not interested, Auto next</sub></td>
  </tr>
</table>

## Architecture

<img src="docs/assets/architecture.svg" alt="System architecture: Android remote, Rune GPU monitor app, on-demand Chromium CDP engine, and T3 Code Social Finds pipeline" width="100%" />

## Install

Requires Rust, `/usr/lib/chromium/chromium`, Hyprland, and Tailscale (`t3` CLI for *Send to T3*).

```bash
deploy/rune.sh          # clone pinned Rune + apply 1-line text-shaping patch
bench/build.sh release  # build ./bin/doom
deploy/install.sh       # install ~/.local/bin/doom + systemd user services
```

Hyprland rules (`~/.config/hypr/hyprland.lua`):

```lua
o.window("doomscroller", { workspace = "name:doom silent", fullscreen = true, no_anim = true })
o.window("doom-engine",  { workspace = "name:doom-engine silent", no_anim = true })
```

**Android remote:** turn on Tailscale, install [`phone/doom.apk`](https://github.com/acephos/doomscroller/raw/main/phone/doom.apk) (or build via `phone/build.sh`), and enter the computer's Tailscale address once (tap the computer in the Tailscale app's list; the address at the top is the phone's own). A tablet works the same way. The volume slider and the phone's own volume buttons turn the computer's speaker up and down. Run `doom help` for CLI commands.

---

**Docs:** [Architecture & Protocols](docs/ARCHITECTURE.md) · [Agent Guide](AGENTS.md) · [Benchmarks](bench/RESULTS.md)  
**Credits:** [Rune](https://github.com/anomalyco/rune) · [Open Runde](https://github.com/lauridskern/open-runde) ([OFL](phone/fonts/OFL.txt)) · [Phosphor Icons](https://phosphoricons.com) (MIT)
