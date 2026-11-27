#!/usr/bin/env bash
# Local release fallback from WSL. CI uses the same signed-update publisher.
# Usage: scripts/release.sh <notes.md> [installer.exe]
set -euo pipefail
cd "$(dirname "$0")/.."

export GITLAB_TOKEN_FILE=${GITLAB_TOKEN_FILE:?set GITLAB_TOKEN_FILE to a file with a GitLab token}
notes=${1:?usage: scripts/release.sh <notes.md> [installer.exe]}
installer=${2:-$(ls -t target/installer/Pilot-*-setup.exe | head -1)}
file=$(basename "$installer")
[[ "$file" =~ ^Pilot-([0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z.-]+)?)-setup\.exe$ ]]
version=${BASH_REMATCH[1]}
[[ -f "$notes" ]]
git branch -r --contains HEAD | grep -q .

cmd.exe /c "scripts\\cargo.cmd build --release -q -p pilot-sign" >/dev/null
profile=$(cmd.exe /c echo %USERPROFILE% | tr -d '\r')
target/release/pilot-sign.exe sign "$profile\\.pilot-release\\update-signing.key" \
    "$(wslpath -aw "$installer")" "$version" "$(cat crates/pilot/resources/update-public-key.txt)"
bash scripts/publish-windows-update.sh "$notes" "$installer"
