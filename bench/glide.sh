#!/bin/bash
# How smoothly a page turns: bench/glide.sh [x|ig]. Sends "next" eight times on the test feed and
# prints the gaps between frames on screen, in ms, for the 260 ms after each. 8.3 is every refresh.
set -euo pipefail
exec 9>"${XDG_RUNTIME_DIR:-/tmp}/doom-heavy.lock"; flock 9
here=$(dirname "$(realpath "$0")"); bin=${DOOM_BIN:-$here/../bin/doom}
work=$(mktemp -d); resident=$(systemctl --user is-active doom || true); systemctl --user stop doom || true
trap 'kill $pid 2>/dev/null; rm -rf "$work"; hyprctl dispatch "hl.dsp.focus({ workspace = \"1\" })" >/dev/null; [[ $resident != active ]] || systemctl --user start doom' EXIT
cp "${DOOM_FEED:-$HOME/Storage/agent/doom-bench}"/{x,ig}.json "$work/"
[[ ${1:-ig} == ig ]] && name=Instagram || name=X
echo "{\"source\":\"$name\",\"auto\":false,\"speed\":3,\"muted\":true}" > "$work/settings.json"
export DOOM_DATA=$work
DOOM_OFFLINE=1 DOOM_FRAME_LOG=$work/frames "$bin" 2>/dev/null 9>&- & pid=$!
sleep 5
for _ in 1 2 3 4 5 6 7 8; do date +%s%N >> "$work/sent"; "$bin" next >/dev/null; sleep 1.2; done
"$bin" exit >/dev/null; wait $pid || true
python3 - "$work" <<'P'
import sys
d=sys.argv[1]; sent=[int(x) for x in open(d+'/sent')]
shown=[int(l.split()[1]) for l in open(d+'/frames') if l.startswith('P') and l.split()[3]=='1']
drawn=[(int(l.split()[1]),int(l.split()[4]),int(l.split()[5])) for l in open(d+'/frames') if l.startswith('E') and l.split()[3]=='D']
allg=[]
for s in sent:
    t=[(p-s)/1e6 for p in shown if 0<=p-s<260e6]; g=[round(b-a,1) for a,b in zip(t,t[1:])]; allg+=g
    u=max(((a+b)/1000,a/1000,b/1000,(w-s)/1e6) for w,a,b in [(s,0,0)]+drawn if 0<=w-s<260e6)
    print(f"first {t[0] if t else -1:5.1f}  slowest draw {u[0]:5.1f} (layout {u[1]:.1f}, drawing {u[2]:.1f}, at {u[3]:.0f})  gaps",*(f"{x:.0f}" for x in g))
allg.sort(); print("on time %d%%"%(100*sum(x<9 for x in allg)/max(1,len(allg))),"worst",allg[-1] if allg else None)
P
