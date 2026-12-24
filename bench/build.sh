#!/bin/bash
# Builds into ./bin/doom: bench/build.sh [quick|release]. Dependencies are shared between checkouts.
set -euo pipefail
cd "$(dirname "$(realpath "$0")")/.."
exec 9>"${XDG_RUNTIME_DIR:-/tmp}/doom-heavy.lock"; flock 9
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$HOME/Projects/.doom-target}
profile=${1:-quick}
RUSTFLAGS="${RUSTFLAGS:-} -C force-unwind-tables=no" nice cargo build --locked --profile "$profile" 9>&-
mkdir -p bin; cp -f "$CARGO_TARGET_DIR/$profile/doom" bin/doom
