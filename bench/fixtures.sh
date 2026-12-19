#!/bin/bash
# Makes a fixed local feed for measuring: bench/fixtures.sh DIR, then DOOM_DATA=DIR doom
set -euo pipefail
dir=$(realpath -m "${1:?usage: fixtures.sh DIR}"); mkdir -p "$dir"
ff() { nice ffmpeg -v error -y "$@"; }
for i in 1 2 3 4; do
  [[ -f $dir/v$i.mp4 ]] || ff -f lavfi -i "mandelbrot=s=720x1280:r=30:start_scale=$i" -f lavfi -i "sine=f=$((i * 110)):r=44100" -t 8 \
    -c:v libx264 -preset veryfast -profile:v high -pix_fmt yuv420p -b:v 2200k -c:a aac "$dir/v$i.mp4"
  ff -i "$dir/v$i.mp4" -frames:v 1 "$dir/v$i.jpg"
done
for i in 1 2 3 4 5 6; do ff -f lavfi -i "gradients=s=1200x900:seed=$i:n=5" -frames:v 1 "$dir/p$i.jpg"; done
ff -f lavfi -i "gradients=s=96x96:seed=9" -frames:v 1 "$dir/a.jpg"
python3 -I - "$dir" <<'P'
import json, sys, time
d = sys.argv[1]; now = int(time.time())
words = "The quick brown fox jumps over the lazy dog while everyone keeps scrolling past it. 🚀 हिन्दी 日本語 ".split()
def post(i, kind):
    n = [6, 25, 60, 110][i % 4]
    text = " ".join(words[(i + k) % len(words)] for k in range(n))
    p = dict(id=f"{kind}{i}", author=f"Person {i}", handle=f"person{i}", avatar=f"{d}/a.jpg", text=text, at=now - i * 977,
             media=[], likes=i * 1234, replies=i * 17, reposts=i * 31, views=i * 98765, reposted_by=None, quote=None)
    photo = lambda k: dict(image=f"{d}/p{k % 6 + 1}.jpg", video=None, w=1200, h=900)
    video = dict(image=f"{d}/v{i % 4 + 1}.jpg", video=f"{d}/v{i % 4 + 1}.mp4", w=720, h=1280)
    if kind == "ig": p["media"] = [video] if i % 5 else [photo(i)]
    elif i % 3 == 1: p["media"] = [photo(i + k) for k in range(i % 4 + 1)]
    elif i % 6 == 2: p["media"] = [video]
    if kind == "x" and i % 7 == 3: p["quote"] = post(i + 1000, "x")
    return p
for kind in ("x", "ig"):
    json.dump([post(i, kind) for i in range(1, 201)], open(f"{d}/{kind}.json", "w"))
P
