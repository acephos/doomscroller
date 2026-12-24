#!/bin/bash
# Tests and builds doom-remote into bin/: duo run -m 2 --get bin/doom-remote -- remote/build.sh
# `remote/build.sh test` only tests. The program is made of this folder and of lane/blood.
set -euo pipefail
cd "$(dirname "$(realpath "$0")")"
blood=$(command -v blood || echo ~/.blood/bin/blood)
mkdir -p .work/r .work/l ../bin
rm -f .work/?/*.blood
cp ./*.blood .work/r/
cp ../lane/blood/*.blood .work/l/
echo 'Workspace { members: ["l", "r"] }' > .work/workspace.blood
cd .work
"$blood" test
[[ ${1:-} != test ]] || exit 0
# --strip-blame leaves out where in the source a check stopped it; build without it to know.
"$blood" build remote.main --release --opt s --strip-blame -o doom-remote
strip doom-remote
mv doom-remote ../../bin/doom-remote
ls -l ../../bin/doom-remote
