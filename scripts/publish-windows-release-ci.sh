#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
[[ "$CI_COMMIT_REF_PROTECTED" == true && "$CI_COMMIT_TAG" =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-beta(\.[0-9]+)?)?$ ]]
: "${PILOT_UPDATE_SIGNING_KEY:?configure the protected File variable for windows-release}"
version=${CI_COMMIT_TAG#v}
mkdir -p target/installer
installer="target/installer/Pilot-$version-setup.exe"
bash scripts/download-ci-package.sh pilot-ci-installer target/windows-installer "$installer"
cargo run --locked --release -q -p pilot-sign -- sign "$PILOT_UPDATE_SIGNING_KEY" "$installer" "$version" \
    "$(cat crates/pilot/resources/update-public-key.txt)"
notes=target/windows-release-notes.md
printf '%s\n' "${CI_COMMIT_TAG_MESSAGE:-Pilot $version}" > "$notes"
bash scripts/publish-windows-update.sh "$notes" "$installer"
