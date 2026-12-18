#!/usr/bin/env bash
# endpoint-release (#2093) with gcc (CI: .github/workflows/zmk-sim.yml, job relay-sim): builds
# widgets/endpoint_release.c into the host test and runs it. build.ps1 is the same with MSVC.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
widgets="$root/boards/shields/nice_view_custom/widgets"
out="${ENDPOINT_RELEASE_OUT:-$root/target/endpoint-release}"
mkdir -p "$out"
"${CC:-gcc}" -std=c11 -O1 -g -Wall -Wextra -Werror -Wno-unused-parameter \
    -I"$here/include" -I"$widgets" "$here/main.c" -o "$out/endpoint-release"
"$out/endpoint-release"
