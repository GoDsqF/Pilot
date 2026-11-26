#!/usr/bin/env bash
# Build a sandboxed Windows bundle on Linux. This does not publish an update.
set -euo pipefail
cd "$(dirname "$0")/.."

: "${CEF_PATH:?set CEF_PATH to the flat Windows CEF distribution}"
export CEF_PATH
CEF_PATH=$(realpath "$CEF_PATH")
target=x86_64-pc-windows-msvc
out=${1:-target/bundle-ci}
cargo_target=${CARGO_TARGET_DIR:-target}

if [[ -e "$out" || -L "$out" ]]; then
    echo "Bundle destination already exists: $out" >&2
    exit 1
fi

for file in archive.json bootstrap.exe libcef.dll libcef.lib resources.pak icudtl.dat; do
    test -f "$CEF_PATH/$file" || { echo "CEF is missing $file" >&2; exit 1; }
done
test -d "$CEF_PATH/locales"

exports=$(llvm-readobj --coff-exports "$CEF_PATH/libcef.dll")
for name in window tab actions click install; do
    if ! grep -Fxq "  Name: pilot_extension_${name}_v1" <<<"$exports"; then
        echo "CEF is missing the Pilot extension export: $name" >&2
        exit 1
    fi
done

cargo xwin build --locked --release --target "$target" -p pilot --lib

mkdir -p "$out"
for source in "$CEF_PATH"/*; do
    case "${source##*/}" in
        *.dll|*.pak|*.bin|*.dat|vk_swiftshader_icd.json|CREDITS.html)
            install -m 644 "$source" "$out/"
            ;;
    esac
done
cp -R "$CEF_PATH/locales" "$out/locales"
install -m 644 "$CEF_PATH/bootstrap.exe" "$out/pilot.exe"
install -m 644 "$cargo_target/$target/release/pilot.dll" "$out/pilot.dll"
install -m 644 scripts/windows-bundle.manifest "$out/pilot.exe.manifest"
install -m 644 LICENSE "$out/LICENSE-Pilot.txt"
install -m 644 installer/licenses/CEF.txt "$out/LICENSE-CEF.txt"
echo "Windows bundle: $out"
