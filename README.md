# Doomscroller

X and Instagram, full screen on a vertical monitor, scrolling by themselves, with an Android remote.
Written in Rust with [Rune](https://github.com/anomalyco/rune) for one Hyprland (Omarchy) machine.

- **Feeds:** a hidden Chromium, signed in as you, loads the real sites. The app reads the posts from
  what those pages receive and draws them itself. The browser only runs while more posts are needed.
- **Remote:** switch feeds, scroll, like, repost, follow, save, open a post's photos and videos, and
  change accounts. To add an account, you sign in on the site's own page, shown on the phone.
- **Opening:** the app waits out of sight on workspace 96, so opening it is one workspace switch.

## Install

Needs Rust, Chromium at `/usr/lib/chromium/chromium`, Hyprland and Tailscale.

```sh
deploy/rune.sh            # Rune, with a one-line change
bench/build.sh release    # builds bin/doom
deploy/install.sh         # installs it and starts both services
```

Hyprland also needs a rule that opens the `doomscroller` window full screen on workspace 96, and one
that keeps `doom-engine` on a workspace you don't use.

For the phone, install [doom.apk](https://github.com/acephos/doomscroller/raw/main/phone/doom.apk), or build it with `phone/build.sh` (needs the
Android SDK and NDK, Java 17 and Kotlin). It asks once for the computer's Tailscale address.

The remote listens only on the Tailscale address. Anyone in your Tailscale network can use it.

`doom help` lists the commands.
