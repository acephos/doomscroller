#!/bin/bash
# Installs ./bin/doom and restarts the parked app and the phone remote.
set -euo pipefail
cd "$(dirname "$(realpath "$0")")/.."
install -Dm755 -t ~/.local/bin bin/doom
install -Dm644 -t ~/.config/systemd/user deploy/doom.service deploy/doom-remote.service
systemctl --user daemon-reload
systemctl --user enable doom doom-remote 2>/dev/null
systemctl --user restart doom doom-remote
