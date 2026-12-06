#!/usr/bin/env bash
# WorktreeRemove hook, the pair of worktree-create.sh: remove the worktree and
# its branch once Claude Code has decided to discard it. The branch goes only
# if it is merged (`git branch -d`), so an unmerged branch keeps its commits.
set -euo pipefail

input="$(cat)"
path="$(jq -r '.worktree_path' <<<"$input")"
[[ -d "$path" ]] || exit 0

common="$(git -C "$path" rev-parse --path-format=absolute --git-common-dir)"
root="$(dirname "$common")"
branch="$(git -C "$path" branch --show-current)"

git -C "$root" worktree remove --force --force "$path"
if [[ "$branch" == worktree-* ]]; then
  git -C "$root" branch -d "$branch" >&2 ||
    echo "worktree-remove: kept unmerged branch $branch" >&2
fi
