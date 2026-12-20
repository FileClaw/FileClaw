#!/usr/bin/env bash
set -euo pipefail

export GH_REPO=${GH_REPO:-$(gh repo view --json nameWithOwner -q .nameWithOwner)}
exec python3 "$(dirname "$0")/release_notes.py" "${1:?usage: $0 TAG}"
