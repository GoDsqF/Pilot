#!/usr/bin/env bash
# Выпуск Pilot на GitLab (из WSL): подпись, пакет pilot-windows/<версия>, релиз v<версия>.
# Установленные Pilot найдут его сами (crates/pilot/src/shared/update.rs).
#
#   scripts/release.sh <заметки.md> [установщик.exe]
#
# Установщик — самый свежий target/installer/*-setup.exe (scripts\build-installer.cmd), коммит —
# HEAD, он уже должен быть на GitLab. Заметки — «Новое в этой сборке» (markdown), SHA-256
# допишется сам. Ключ подписи — %USERPROFILE%\.pilot-release\update-signing.key (pilot-sign
# keygen); без него установленные Pilot обновление не примут. Токен GitLab — файлом
# ($GITLAB_TOKEN_FILE, по умолчанию ~/.claude/gitlab-token), в выводе не появляется.
set -euo pipefail
cd "$(dirname "$0")/.."

API=https://gitlab.godsq.ru/api/v4/projects/6
TOKEN_FILE=${GITLAB_TOKEN_FILE:-$HOME/.claude/gitlab-token}
NOTES=${1:?usage: scripts/release.sh <notes.md> [installer.exe]}
INSTALLER=${2:-$(ls -t target/installer/Pilot-*-setup.exe | head -1)}
FILE=$(basename "$INSTALLER")
VERSION=${FILE#Pilot-}
VERSION=${VERSION%-setup.exe}
[[ $VERSION =~ ^[0-9A-Za-z.-]+$ ]] || { echo "bad installer name: $FILE" >&2; exit 1; }
[[ -f $NOTES ]] || { echo "no notes file: $NOTES" >&2; exit 1; }
COMMIT=$(git rev-parse HEAD)
git branch -r --contains "$COMMIT" | grep -q . || { echo "HEAD is not pushed" >&2; exit 1; }

echo "[release] $VERSION ($FILE) on ${COMMIT:0:8}"
cmd.exe /c "scripts\\cargo.cmd build --release -q -p pilot-sign" >/dev/null
cmd.exe /c "target\\release\\pilot-sign.exe sign %USERPROFILE%\\.pilot-release\\update-signing.key $(wslpath -w "$INSTALLER") $VERSION"
MANIFEST=$(dirname "$INSTALLER")/update.json
SHA=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["sha256"])' "$MANIFEST")

auth() { printf 'PRIVATE-TOKEN: %s' "$(cat "$TOKEN_FILE")"; }
PACKAGE="$API/packages/generic/pilot-windows/$VERSION"
for f in "$INSTALLER" "$MANIFEST"; do
    code=$(curl -s --noproxy '*' -o /dev/null -w '%{http_code}' -H @<(auth) --upload-file "$f" "$PACKAGE/$(basename "$f")")
    [[ $code == 201 ]] || { echo "upload of $(basename "$f") failed: $code" >&2; exit 1; }
    echo "[release] uploaded $(basename "$f")"
done

BODY=$(python3 - "$NOTES" "$VERSION" "$COMMIT" "$FILE" "$PACKAGE" "$SHA" <<'EOF'
import json, sys
notes, version, commit, file, package, sha = sys.argv[1:]
intro = ("Pilot для Windows 10/11 (x64). Ставится для текущего пользователя, без прав "
         "администратора; новая версия ставится поверх старой. Установленный Pilot обновляется сам.")
text = open(notes, encoding="utf-8").read().strip()
print(json.dumps({
    "name": f"Pilot {version}", "tag_name": f"v{version}", "ref": commit,
    "description": f"{intro}\n\n{text}\n\nSHA-256 установщика: `{sha}`",
    "assets": {"links": [{"name": file, "url": f"{package}/{file}", "link_type": "package"}]},
}, ensure_ascii=False))
EOF
)
code=$(curl -s --noproxy '*' -o /dev/null -w '%{http_code}' -H @<(auth) -H 'Content-Type: application/json' --data-binary "$BODY" "$API/releases")
[[ $code == 201 ]] || { echo "release creation failed: $code" >&2; exit 1; }
echo "[release] https://gitlab.godsq.ru/oss/pilot/-/releases/v$VERSION"
