#!/usr/bin/env bash
# Checks that `cargo run -p client`, the workspace tests and a workspace
# build compile each shared dependency with the same features, so their artefacts are reused across commands and
# across worktrees seeded from the main checkout's target/. Exits non-zero
# and names each crate whose feature sets differ. See
# crates/workspace-hack/Cargo.toml.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# One line per package and feature set, for a package selection and the
# dependency kinds its command builds.
features() {
  cargo tree "$@" -f '{p}|{f}' --prefix none 2>/dev/null |
    sed -e 's/ (\*)$//' -e 's/ (proc-macro)//' |
    awk -F'|' '{split($1, a, " "); print a[1] "@" a[2] "|" $2}' | sort -u
}

features -p client -e normal,build >"$tmp/client"
features --workspace -e normal,build,dev >"$tmp/tests"
features --workspace -e normal,build >"$tmp/build"

status=0
for other in tests build; do
  # Packages both selections build, with differing sets of feature lists.
  diff=$(join -t'|' -j1 \
    <(awk -F'|' '{s[$1] = s[$1] ";" $2} END {for (k in s) print k "|" s[k]}' "$tmp/client" | sort) \
    <(awk -F'|' '{s[$1] = s[$1] ";" $2} END {for (k in s) print k "|" s[k]}' "$tmp/$other" | sort) |
    awk -F'|' '$2 != $3 {print "  " $1 ": client [" $2 "] vs " o " [" $3 "]"}' o="$other")
  if [ -n "$diff" ]; then
    echo "Feature sets differ between client and $other builds:"
    echo "$diff"
    status=1
  fi
done
[ $status -eq 0 ] && echo "Feature sets match across client, test and workspace builds."
exit $status
