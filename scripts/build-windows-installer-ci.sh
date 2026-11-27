#!/usr/bin/env bash
# Package the exact Windows bundle built by the preceding job.
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(sed -nE 's/^version[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/p' Cargo.toml)
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-beta(\.[0-9]+)?)?$ ]]
if [[ -n ${CI_COMMIT_TAG:-} && "$CI_COMMIT_TAG" != "v$version" ]]; then
    echo "Tag $CI_COMMIT_TAG does not match Cargo version $version" >&2
    exit 1
fi

archive="target/pilot-windows-x64-$CI_COMMIT_SHORT_SHA.zip"
bash scripts/download-ci-package.sh pilot-ci-windows target/windows-bundle "$archive"
unzip -q "$archive" -d target/bundle-release

tools=$(mktemp -d)
trap 'rm -rf "$tools"' EXIT
download() {
    local url=$1 sha=$2 file="$tools/${1##*/}"
    curl --fail --silent --show-error --location --retry 2 "$url" -o "$file"
    printf '%s  %s\n' "$sha" "$file" | sha256sum -c -
}
download https://github.com/jrsoftware/issrc/releases/download/is-6_4_3/innosetup-6.4.3.exe \
    f3c42116542c4cc57263c5ba6c4feabfc49fe771f2f98a79d2f7628b8762723b
download https://github.com/electron/rcedit/releases/download/v2.0.0/rcedit-x64.exe \
    3e7801db1a5edbec91b49a24a094aad776cb4515488ea5a4ca2289c400eade2a

export WINEPREFIX="$tools/wine" WINEARCH=win64 WINEDEBUG=-all WINEDLLOVERRIDES='mscoree,mshtml='
if ! wine "$tools/innosetup-6.4.3.exe" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART \
    /SP- /PORTABLE=1 '/DIR=C:\InnoSetup' '/LOG=C:\InnoSetup.log'; then
    cat "$WINEPREFIX/drive_c/InnoSetup.log" >&2 || true
    exit 1
fi
wine "$tools/rcedit-x64.exe" "$(winepath -w "$PWD/target/bundle-release/pilot.exe")" \
    --set-icon "$(winepath -w "$PWD/crates/pilot/resources/win/pilot.ico")" \
    --set-file-version "${version%%-*}.0" --set-product-version "${version%%-*}.0" \
    --set-version-string FileVersion "$version" --set-version-string ProductVersion "$version" \
    --set-version-string FileDescription Pilot --set-version-string ProductName Pilot \
    --set-version-string CompanyName Pilot --set-version-string OriginalFilename pilot.exe
wine "$WINEPREFIX/drive_c/InnoSetup/ISCC.exe" "/DAppVersion=$version" \
    "$(winepath -w "$PWD/installer/pilot.iss")"

file="Pilot-$version-setup.exe"
url="$CI_API_V4_URL/projects/$CI_PROJECT_ID/packages/generic/pilot-ci-installer/$CI_JOB_ID/$file"
curl --fail --silent --show-error --header "JOB-TOKEN: $CI_JOB_TOKEN" \
    --upload-file "target/installer/$file" "$url"
printf '%s\n' "$url" | tee target/windows-installer-url.txt
(cd target/installer && sha256sum "$file") | tee target/windows-installer-sha256.txt
