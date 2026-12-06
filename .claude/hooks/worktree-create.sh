#!/usr/bin/env bash
# WorktreeCreate hook: make <repo>/.claude/worktrees/<name> on branch
# worktree-<name> from the caller's HEAD.
#
# It exists to run a plain `git worktree add`, which fires the post-checkout
# hook in ~/.gitconfig (git-seed-worktree). That hook gives the worktree a
# copy-on-write clone of the main checkout's target/, so the first build reuses
# compiled dependencies but writes to a directory of its own. Claude Code's
# built-in worktree creation does not fire post-checkout.
#
# The hook's JSON arrives on stdin. The worktree's absolute path must be the
# last line of stdout, so everything else goes to stderr.
set -euo pipefail
exec 3>&1 1>&2

input="$(cat)"
name="$(jq -r '.name' <<<"$input")"
cwd="$(jq -r '.cwd // empty' <<<"$input")"
cwd="${cwd:-$PWD}"

if [[ ! "$name" =~ ^[A-Za-z0-9._-]+$ || "$name" == .* ]]; then
  echo "worktree-create: refusing name '$name'"
  exit 1
fi

# The main checkout, even when the caller is itself in a worktree.
common="$(git -C "$cwd" rev-parse --path-format=absolute --git-common-dir)"
root="$(dirname "$common")"
dest="$root/.claude/worktrees/$name"
branch="worktree-$name"

if [[ ! -d "$dest" ]]; then
  mkdir -p "$root/.claude/worktrees"
  if git -C "$root" show-ref --verify --quiet "refs/heads/$branch"; then
    git -C "$root" worktree add "$dest" "$branch"
  else
    git -C "$root" worktree add -b "$branch" "$dest" "$(git -C "$cwd" rev-parse HEAD)"
  fi
fi

echo "$dest" >&3
