# Native Performance Results Log

<div align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../docs/assets/doom-memory-dark.svg">
  <img src="../docs/assets/doom-memory-light.svg" width="760" alt="Memory of the window in megabytes, where it began and now">
</picture>
</div>

Hardware: Mac mini, Intel i5-4308U (Haswell, 2C/4T, AVX2/BMI2/FMA), Intel Iris 5100 (Mesa `hasvk`, Vulkan 1.2), 8 GB RAM, 1080x1920@120 Hz portrait HDMI-A-2, Arch Linux + Hyprland.

## Goals

| Goal | Target |
| --- | --- |
| PSS (X scrolling / IG playing) | <= 25 MB |
| PSS (parked, hidden workspace, last frame drawn) | <= 10 MB, 0% CPU, 0 wakeups |
| CPU (X auto scroll / IG reel playing) | <= 2% / <= 3% of 1 core |
| Cold start to first real frame | <= 50 ms |
| X auto scroll frame pacing (60 s) | Locked 120 fps, 0 dropped frames (`> 12.5 ms`) |
| Binary size | < 5 MB |
| GPU activity | Asleep as much as possible; 0 work at rest when paused |

---

## 0. Baseline (`quick` profile, commit `7ef5aa1` + `wp_presentation` instrumentation)

Measured with `bench/measure.sh` (3 runs each for X 20s, IG 20s, and Parked X 10s after 12s settle; 1 run Paused X 10s). Frame intervals come directly from Hyprland's Wayland `wp_presentation` (`presentation-time`) feedback via `App::on_frame_presented`.

### Median Summary

| Feed | `window_ms` | `first_drawn_ms` | `first_present_ms` | `pss_mb` | `anon_mb` | `gpu_total_mb` | `cpu_%` | `gpu_awake_%` | `fps` | `dropped_120` | `p50 / p99 / max (ms)` | `wakeups/s` | `threads` | `bin_mb` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- | ---: | ---: | ---: |
| **X** (20s, 3 runs) | 547 | 480.8 | 1108.7* | 164.9 | 89.8 | 104.6 | 42.6 | 92.0 | 63.2 | 905 | 16.67 / 33.34 / 100.0 | 172.0 | 23 | 55.7 |
| **IG** (20s, 3 runs) | 539 | 491.8 | 514.1 | 179.9 | 106.4 | 90.2 | 37.1 | 70.0 | 31.9 | — | 33.33 / 58.34 / 108.34 | 466.9 | 30 | 55.7 |
| **Parked** (10s, 3 runs) | — | — | — | 150.3 | 78.8 | 84.5 | 0.9 | 0.0 | 0.0 | 0 | — (0 drawn) | 46.2 | 16 | 55.7 |
| **Paused** (10s, 1 run) | — | — | — | 150.9 | 78.5 | 68.0 | 0.9 | 0.0 | 0.0 | 0 | — (0 drawn) | 11.8 | 22 | 55.7 |

*\*494.0 ms when workspace 96 was already focused before launch; 1108.7–1344.6 ms when Hyprland created workspace 96 on spawn.*

### Raw Baseline Runs

- X:
  - `window_ms=500 first_drawn_ms=474.4 first_present_ms=494.0 pss_mb=163.0 anon_mb=85.7 gpu_total_mb=103.3 cpu=51.9% gpu_awake=94.3% fps=68.8 dropped_120=881 p50=16.66 p99=25.00 max=100.00`
  - `window_ms=547 first_drawn_ms=480.8 first_present_ms=1108.7 pss_mb=165.1 anon_mb=90.6 gpu_total_mb=104.6 cpu=40.1% gpu_awake=89.2% fps=59.9 dropped_120=905 p50=16.67 p99=50.01 max=125.01`
  - `window_ms=736 first_drawn_ms=649.3 first_present_ms=1344.6 pss_mb=164.9 anon_mb=89.8 gpu_total_mb=104.6 cpu=42.6% gpu_awake=92.0% fps=63.2 dropped_120=945 p50=16.67 p99=33.34 max=50.00`
- IG:
  - `window_ms=470 first_drawn_ms=440.7 first_present_ms=468.0 pss_mb=178.1 anon_mb=106.4 gpu_total_mb=90.2 cpu=37.1% gpu_awake=77.6% fps=31.5 p50=33.33 p99=58.34 max=108.34`
  - `window_ms=678 first_drawn_ms=629.6 first_present_ms=645.0 pss_mb=191.2 anon_mb=116.3 gpu_total_mb=90.2 cpu=34.4% gpu_awake=70.0% fps=31.9 p50=33.33 p99=58.34 max=125.00`
  - `window_ms=539 first_drawn_ms=491.8 first_present_ms=514.1 pss_mb=179.9 anon_mb=101.9 gpu_total_mb=90.2 cpu=38.5% gpu_awake=67.1% fps=32.4 p50=33.33 p99=58.34 max=108.34`
- Parked (`PARKED=1 PARK_SETTLE=12`):
  - `pss_mb=155.9 anon_mb=80.8 gpu_total_mb=84.6 cpu=1.1% gpu_awake=-0.7% drawn=0 threads=16`
  - `pss_mb=143.5 anon_mb=71.9 gpu_total_mb=67.2 cpu=0.3% gpu_awake=-0.7% drawn=0 threads=16`
  - `pss_mb=150.3 anon_mb=78.8 gpu_total_mb=84.5 cpu=0.9% gpu_awake=0.0% wakeups=46.2/s drawn=0 threads=16`

### Baseline Profile Breakdown

1. **Binary (55.7 MiB file / 42.1 MiB VM)**:
   - `.strtab` + `.symtab`: 13.65 MiB (`strip = "debuginfo"`).
   - `.eh_frame` + `.eh_frame_hdr`: 3.52 MiB.
   - `.text` (31.9 MiB) + `.rodata` (4.04 MiB): `rune_runtime` 7.1 MiB, `aws_lc`+`rustls`+`ureq` ~2.0 MiB, `rune_text` 1.87 MiB, `UBER_ARCHIVE` 987 KiB, `EFFECTS_ARCHIVE` 364 KiB, unused Rune crates (`a11y`, `wgsl`, `svg`, `edit`, `shell`, `render_fx`, `dbus`, `x11`, `spell`, `devtools`, `embedded-fonts`).
2. **PSS (165–180 MiB)**:
   - `[anon]` + `[heap]`: 79–90 MiB (heaptrack: 33 MiB decoded RGBA + CPU mipmaps in `rune_image`, 16.6 MiB upload worker staging `Vec<u8>` in `upload_batch_shared_encoder`, 5 MiB GStreamer registry/pipelines, glibc per-thread arena fragmentation across 23–30 threads).
   - Resident binary: 32.6 MiB.
   - Shared libraries: **41.2 MiB** — dominated by `libgstlibav.so` pulling in FFmpeg (`libavcodec`, `libavfilter`, `libavformat`, `libx265`, `librav1e`, `libaom`, `libSvtAv1Enc`, `librsvg`, `libgnutls`, `libcrypto`, `libSPIRV-Tools-opt`, etc. ~20+ MiB just for AAC audio!), GStreamer/GLib/PulseAudio (~10 MiB), `libvulkan_intel_hasvk.so` (3.47 MiB), **unused `libvulkan_intel.so` (2.42 MiB)**, and `libicuuc.so`+`libicudata.so` (2.56 MiB).
   - Fonts: **8.5–9.4 MiB** — `fontconfig.rs::preload_common_fallbacks` eagerly loads all 7 weights of `NotoSansCJK-*.ttc` (6.35 MiB) + fontconfig cache (0.55 MiB).
3. **Cold Start (475–555 ms)**:
   - `execve` -> `main()`: ~51 ms loading 55.7 MiB binary + relocations.
   - `main()` -> `window.created`: ~38 ms (`Doom::new` reading both `x.json` + `ig.json`, Wayland + prewarm).
   - `window.created` -> `frame.first.layout`: **213 ms** (fontconfig + 7x NotoSansCJK + ICU + first layout).
   - `cpu_first.needs_gpu` -> `frame.first.presented`: **130 ms** — `Player` mounted on frame 1 forces `cpu-boot` to abort (`NativeSurface` on frame 1) and wait for full Vulkan init + shader compilation.
4. **CPU & Frame Rate (X: 42.6% CPU, 63.2 fps; IG: 37.1% CPU, 31.9 fps)**:
   - X auto-scroll moves by fractional pixels (`110 * dt`), which causes Rune's scroll-blit detector to return `FastScrollDelta::FractionalShift` and repaint the full 1080x1920 screen every frame (`update_p50=2.56 ms`, `encode_p50=2.11 ms`, plus full-screen GPU shading > 8.33 ms -> drops to 60 Hz!).
   - IG: `Player` created before GPU ready -> `ns_linux::import_target()` is `None` -> falls back from zero-copy DMABUF to CPU `gst_video_frame_copy` (`memcpy` twice per frame) + Vulkan upload + `clear_pages` in `queue_submit`, while rebuilding UI every frame (`27%` CPU on main thread alone!).
   - `poll()` runs `serde_json::json!(...).to_string()` (`publish()`), `direct_videos()`, and `hold_images()` allocations every tick, and wakes every 250 ms even when paused/parked.

---
