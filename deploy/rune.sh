#!/bin/bash
# Puts Rune next to this folder, at the version this app is built with and with one change to it.
set -euo pipefail
here=$(dirname "$(realpath "$0")"); rune=$here/../../rune-doom
[[ ! -e $rune ]] || { echo "Already there: $(realpath "$rune")"; exit 0; }
git clone -q https://github.com/anomalyco/rune "$rune"
git -C "$rune" checkout -q e469516fa697b911086fe5a9394c4f4ea1dcb235
git -C "$rune" apply "$here/rune.patch"
