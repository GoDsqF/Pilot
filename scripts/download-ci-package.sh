#!/usr/bin/env bash
# Download the package referenced by the preceding job's small artifacts.
set -euo pipefail
registry=${1:?registry package name}
reference=${2:?artifact base path}
destination=${3:?destination file}
file=$(basename "$destination")
prefix="$CI_API_V4_URL/projects/$CI_PROJECT_ID/packages/generic/$registry/"
url=$(cat "$reference-url.txt")
job=${url#"$prefix"}
job=${job%%/*}
[[ "$job" =~ ^[0-9]+$ && "$url" == "$prefix$job/$file" ]]
read -r sha expected < "$reference-sha256.txt"
[[ "$sha" =~ ^[a-f0-9]{64}$ && "$expected" == "$file" ]]
curl --fail --silent --show-error --retry 2 --header "JOB-TOKEN: $CI_JOB_TOKEN" \
    "$url" -o "$destination"
printf '%s  %s\n' "$sha" "$destination" | sha256sum -c -
