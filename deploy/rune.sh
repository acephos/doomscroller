#!/bin/bash
# Puts Rune next to this folder: the fork with the changes this app needs, at the version it is built with.
set -euo pipefail
here=$(dirname "$(realpath "$0")"); rune=$here/../../rune-doom
[[ ! -e $rune ]] || { echo "Already there: $(realpath "$rune")"; exit 0; }
git clone -q -b doom https://github.com/acephos/rune "$rune"
git -C "$rune" checkout -q 08df20f04684453332ff73daa9e266e234251f7a
