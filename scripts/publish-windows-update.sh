#!/usr/bin/env bash
# Publish a signed update to the registry, then create the release clients discover.
set -euo pipefail
cd "$(dirname "$0")/.."
notes=${1:?release notes file}
installer=${2:?signed installer path}
file=$(basename "$installer")
manifest="$(dirname "$installer")/update.json"
version=$(jq -er .version "$manifest")
sha=$(jq -er .sha256 "$manifest")
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z.-]+)?$ ]]
[[ "$file" == "Pilot-$version-setup.exe" && $(jq -er .file "$manifest") == "$file" ]]
printf '%s  %s\n' "$sha" "$installer" | sha256sum -c -
commit=$(git rev-parse HEAD)
tag="v$version"

release_branch=${CI_DEFAULT_BRANCH:-main}
fetch_options=(--no-tags)
if [[ $(git rev-parse --is-shallow-repository) == true ]]; then
    fetch_options+=(--unshallow)
fi
git fetch "${fetch_options[@]}" origin "refs/heads/$release_branch"
if ! git merge-base --is-ancestor "$commit" FETCH_HEAD; then
    echo "Merge $tag's commit into $release_branch before publishing the release." >&2
    exit 1
fi

if [[ -n ${CI_JOB_TOKEN:-} ]]; then
    [[ "$tag" == "$CI_COMMIT_TAG" && "$commit" == "$CI_COMMIT_SHA" ]]
    api="$CI_API_V4_URL/projects/$CI_PROJECT_ID"
    auth() { printf 'JOB-TOKEN: %s\n' "$CI_JOB_TOKEN"; }
else
    api=https://gitlab.godsq.ru/api/v4/projects/6
    auth() { printf 'PRIVATE-TOKEN: %s\n' "$(cat "$GITLAB_TOKEN_FILE")"; }
fi
request() { curl --silent --show-error --header @<(auth) "$@"; }
response=$(mktemp)
trap 'rm -f "$response"' EXIT
status=$(request -o "$response" -w '%{http_code}' "$api/releases/$tag")
case "$status" in
    200)
        jq -e --arg sha "$sha" --arg commit "$commit" \
            '.commit.id == $commit and (.description | contains($sha))' "$response" >/dev/null
        echo "[release] $tag already published"
        exit 0
        ;;
    404) ;;
    *) echo "Checking release $tag failed: HTTP $status" >&2; exit 1 ;;
esac

released_at=
case "$version" in
    *-beta|*-beta.*)
        # Older clients read GitLab's latest permalink and cannot filter out betas.
        stable=$(request --fail "$api/releases?order_by=released_at&sort=desc&per_page=30" |
            jq -er '[.[] | select(.upcoming_release != true and (.tag_name | test("^v[0-9]+\\.[0-9]+\\.[0-9]+$")))] | first | .released_at')
        released_at=$(date -u -d "$stable - 1 second" +%Y-%m-%dT%H:%M:%SZ)
        ;;
esac

package="$api/packages/generic/pilot-windows/$version"
for path in "$installer" "$manifest"; do
    url="$package/$(basename "$path")"
    status=$(request -o "$response" -w '%{http_code}' "$url")
    case "$status" in
        200) cmp -s "$path" "$response" || { echo "Different file already exists at $url" >&2; exit 1; } ;;
        404) request --fail --upload-file "$path" "$url" ;;
        *) echo "Checking $url failed: HTTP $status" >&2; exit 1 ;;
    esac
done

body=$(jq -n --arg version "$version" --arg tag "$tag" --arg commit "$commit" \
    --rawfile notes "$notes" --arg sha "$sha" --arg file "$file" --arg url "$package/$file" \
    --arg released_at "$released_at" '
    {
        name: ("Pilot " + $version), tag_name: $tag, ref: $commit,
        description: ("Pilot для Windows 10/11 (x64).\n\n" + $notes + "\n\nSHA-256 установщика: `" + $sha + "`"),
        assets: {links: [{name: $file, url: $url, link_type: "package"}]}
    } + (if $released_at == "" then {} else {released_at: $released_at} end)')
request --fail --header 'Content-Type: application/json' --data-binary "$body" "$api/releases" |
    jq -er '._links.self'
