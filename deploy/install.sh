#!/bin/bash
# Installs ./bin/doom and ./bin/doom-remote and restarts the parked app and the phone remote.
set -euo pipefail
cd "$(dirname "$(realpath "$0")")/.."
install -Dm755 -t ~/.local/bin bin/doom bin/doom-remote
install -Dm644 -t ~/.config/systemd/user deploy/doom.service deploy/doom-remote.service
systemctl --user daemon-reload
systemctl --user enable doom doom-remote 2>/dev/null
systemctl --user restart doom doom-remote
