#!/bin/bash
# Measures the app on the fixed feed: bench/measure.sh [x|ig] [SECONDS]
# Takes over the monitor (workspace doom, where Hyprland opens the app) and puts the always-running
# copy aside meanwhile. Prints one JSON line.
# Optional env: SHOT=file.png, PAUSED=1 (visible paused), PARKED=1 (hidden workspace with last frame
# drawn), NEXT=1 (auto scroll off, one page every half second; only frames while moving count).
# One build or measurement runs at a time on this two-core machine, across all checkouts.
set -euo pipefail
exec 9>"${XDG_RUNTIME_DIR:-/tmp}/doom-heavy.lock"; flock 9
source=${1:-x} secs=${2:-20}
here=$(dirname "$(realpath "$0")"); bin=${DOOM_BIN:-$here/../bin/doom}
feed=${DOOM_FEED:-$HOME/Storage/agent/doom-bench}
[[ -f $feed/x.json ]] || "$here/fixtures.sh" "$feed" >&2
work=$(mktemp -d); resident=$(systemctl --user is-active doom || true)
finish() {
  kill "${pid:-0}" 2>/dev/null || true; rm -rf "$work"
  hyprctl dispatch 'hl.dsp.focus({ workspace = "1" })' >/dev/null
  [[ $resident != active ]] || systemctl --user start doom
}
trap finish EXIT
systemctl --user stop doom 2>/dev/null || true
cp "$feed"/{x,ig}.json "$work/"
[[ ${NEXT:-0} == 1 ]] && auto=false || auto=true
[[ $source == ig ]] && name=Instagram || name=X
echo "{\"source\":\"$name\",\"auto\":$auto,\"speed\":3,\"muted\":true}" > "$work/settings.json"
ws=name:doom
hyprctl dispatch 'hl.dsp.focus({ workspace = "name:doom" })' >/dev/null

start=$(date +%s%N)
DOOM_DATA=$work DOOM_OFFLINE=1 DOOM_FRAME_LOG="$work/frames.log" "$bin" 2>"$work/log" 9>&- & pid=$!
until hyprctl clients -j | grep -q "\"pid\": $pid,"; do
  kill -0 $pid || { cat "$work/log" >&2; exit 1; }; sleep 0.005
done
opened=$(( ($(date +%s%N) - start) / 1000000 ))
hyprctl dispatch "hl.dsp.focus({ workspace = \"$ws\" })" >/dev/null

# Haswell has no per-app GPU time, so this is how long the GPU (compositor included) was out of sleep.
asleep() { cat /sys/class/drm/card*/gt/gt0/rc6_residency_ms | head -1; }
cpu() { awk '{print $14 + $15}' /proc/$pid/stat; }          # 10 ms ticks
ctx() { awk '/^voluntary_ctxt_switches:/{print $2+0}' "/proc/$pid/status" 2>/dev/null; }
gpu() { cat /proc/$pid/fdinfo/* 2>/dev/null | awk -v k="$1" '/^drm-client-id/{id=$2} $1==k":"{v[id]=$2*($3=="MiB"?1024:1)} END{for(i in v)s+=v[i]; printf "%.0f", s}'; }
if [[ ${PARKED:-0} == 1 ]]; then
  sleep 2
  DOOM_DATA=$work "$bin" pause >/dev/null 2>&1 || true
  hyprctl dispatch 'hl.dsp.focus({ workspace = "1" })' >/dev/null
  sleep "${PARK_SETTLE:-4}"
elif [[ ${PAUSED:-0} == 1 ]]; then
  sleep 1
  DOOM_DATA=$work "$bin" pause >/dev/null 2>&1 || true
  sleep 3
else
  sleep 4
fi
c0=$(cpu) g0=$(asleep) sw0=$(ctx) t0=$(date +%s%N) peak=0
for ((i = 0; i < secs; i++)); do
  if [[ ${NEXT:-0} == 1 ]]; then
    for _ in 1 2; do DOOM_DATA=$work "$bin" next >/dev/null; sleep 0.46; done
  else sleep 1; fi
  pss=$(awk '/^Pss:/{print $2}' /proc/$pid/smaps_rollup); ((pss > peak)) && peak=$pss
done
t1=$(date +%s%N)
ms=$(( (t1 - t0) / 1000000 )) c1=$(cpu) g1=$(asleep) sw1=$(ctx)
priv=$(awk '/^Private/{s+=$2} END{print s+0}' /proc/$pid/smaps_rollup)
anon=$(awk '/^Anonymous/{s+=$2} END{print s+0}' /proc/$pid/smaps_rollup)
gm=$(gpu drm-total-system0); gm=${gm:-0}
gr=$(gpu drm-resident-system0); gr=${gr:-0}
th=$(ls /proc/$pid/task | wc -l)
size=$(stat -Lc %s "$bin")
[[ -z ${SHOT:-} ]] || grim "$SHOT"

# Clean exit so DOOM_FRAME_LOG flushes its wp_presentation timestamps.
DOOM_DATA=$work "$bin" exit >/dev/null 2>&1 || true
for _ in {1..40}; do kill -0 "$pid" 2>/dev/null || break; sleep 0.05; done
kill "$pid" 2>/dev/null || true
wait "$pid" 2>/dev/null || true

python3 - "$source" "$opened" "$pss" "$peak" "$priv" "$anon" "$gm" "$gr" \
  "$((c1 - c0))" "$((g1 - g0))" "$((sw1 - sw0))" "$ms" "$th" "$size" "$start" "$t0" "$t1" "$work/frames.log" "${PAUSED:-0}" "${PARKED:-0}" "${SHOW_MARKS:-0}" "${NEXT:-0}" <<'PY'
import json, sys, os

source = sys.argv[1]
opened, pss, peak, priv, anon, gm, gr, c, g, sw, ms, th, size, start_ns, t0_ns, t1_ns = map(int, sys.argv[2:18])
log_path, paused, parked, show_marks = sys.argv[18], sys.argv[19] == "1", sys.argv[20] == "1", sys.argv[21] == "1"

first_drawn_ms = None
first_present_ms = None
drawn_frames = 0
presented_mono = []
discarded_frames = 0
updates_us = []
encodes_us = []
marks = []

if os.path.exists(log_path):
    with open(log_path) as f:
        for line in f:
            parts = line.split()
            if not parts:
                continue
            tag = parts[0]
            if tag == "E" and len(parts) >= 6:
                wall, mono, code, up, en = int(parts[1]), int(parts[2]), parts[3], int(parts[4]), int(parts[5])
                if code == "D":
                    if first_drawn_ms is None:
                        first_drawn_ms = round((wall - start_ns) / 1e6, 1)
                    if t0_ns <= wall <= t1_ns:
                        drawn_frames += 1
                        updates_us.append(up)
                        encodes_us.append(en)
            elif tag == "P" and len(parts) >= 4:
                wall, mono, ok = int(parts[1]), int(parts[2]), int(parts[3])
                if ok == 1 and first_present_ms is None:
                    first_present_ms = round((wall - start_ns) / 1e6, 1)
                if t0_ns <= wall <= t1_ns:
                    if ok == 1:
                        presented_mono.append(mono)
                    else:
                        discarded_frames += 1
            elif tag == "M" and len(parts) >= 3:
                marks.append((parts[1], parts[2]))

intervals = [(presented_mono[i] - presented_mono[i - 1]) / 1000.0 for i in range(1, len(presented_mono))]
if sys.argv[22] == "1":
    intervals = [dt for dt in intervals if dt < 100]  # the rests between pages
def pct(vals, q):
    if not vals:
        return None
    s = sorted(vals)
    idx = min(len(s) - 1, int(round((len(s) - 1) * q)))
    return round(s[idx], 2)

dropped_120 = sum(1 for dt in intervals if dt > 12.5)
fps = round(len(presented_mono) * 1000.0 / ms, 1) if ms > 0 else 0.0

out = {
    "feed": source,
    "window_ms": opened,
    "first_drawn_ms": first_drawn_ms,
    "first_present_ms": first_present_ms,
    "pss_mb": round(pss / 1024.0, 1),
    "peak_pss_mb": round(peak / 1024.0, 1),
    "private_mb": round(priv / 1024.0, 1),
    "anon_mb": round(anon / 1024.0, 1),
    "gpu_total_mb": round(gm / 1024.0, 1),
    "gpu_resident_mb": round(gr / 1024.0, 1),
    "cpu_pct_of_one_core": round(c * 1000.0 / ms, 1),
    "gpu_awake_pct": round(100.0 - 100.0 * g / ms, 1),
    "wakeups_per_s": round(sw * 1000.0 / ms, 1) if ms > 0 else 0.0,
    "threads": th,
    "binary_mb": round(size / 1048576.0, 1),
    "drawn_frames": drawn_frames,
    "presented_frames": len(presented_mono),
    "discarded_frames": discarded_frames,
    "fps": fps,
    "dropped_120": dropped_120,
    "frame_p50_ms": pct(intervals, 0.50),
    "frame_p99_ms": pct(intervals, 0.99),
    "frame_max_ms": round(max(intervals), 2) if intervals else None,
    "update_p50_ms": round(pct(updates_us, 0.50) / 1000.0, 2) if updates_us else None,
    "encode_p50_ms": round(pct(encodes_us, 0.50) / 1000.0, 2) if encodes_us else None,
}
if parked:
    out["parked"] = True
elif paused:
    out["paused"] = True
print(json.dumps(out, separators=(",", ":")))
if show_marks and marks:
    sys.stderr.write("MARKS: " + " ".join(f"{k}={v}ms" for k, v in marks) + "\n")
PY
cat "$work/log" >&2
