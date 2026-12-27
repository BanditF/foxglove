#!/usr/bin/env bash
# Planner merge helper: merge one PR after the local gate passes.
#
#   scripts/merge-pr.sh <worktree> <PR> <base>
#   scripts/merge-pr.sh fox-mm 123 main
#   scripts/merge-pr.sh fox-rm 124 release/0.1
#
# Steps: retarget the PR to <base> if it is stacked on another branch, check out the PR
# head detached in <workspace>\worktrees\<worktree>, merge <base> in, run
# scripts/check.ps1 (which takes its own build slot), push the merge to the PR branch,
# `gh pr merge --squash` (one squash commit per PR), then run clean-worktrees.ps1 -Apply.
# The local check.ps1 is the only merge gate here; GitHub cloud checks are advisory and are not waited for.
#
# The worktree (fox-mm, fox-rm) is a spare checkout this script reuses; it is not created
# for you. If it is missing, make it once: `git worktree add --detach <WT_ROOT>/fox-mm origin/main`.
# This PC's Planner merges through the worktrees\_gate\gate-pr.sh pipeline instead (it makes its
# own worktree per PR); this script stays as the plain fallback.
#
# Rules: one job per worktree at a time; fox-mm for main and fox-rm for release/0.1, each
# with its own CARGO_TARGET_DIR; merge only PRs their author marked "ready to merge".
set -u

wt=${1:?worktree}; n=${2:?PR}; base=${3:?base}
R=BanditF/foxglove
# Where the worktrees are: FOXGLOVE_WORKTREES, else tools/local.toml (scripts/local_config.py),
# else `worktrees` beside the main checkout.
WT_ROOT=${FOXGLOVE_WORKTREES:-$(python "$(dirname "$0")/local_config.py" get worktrees.root 2>/dev/null)}
if [ -z "$WT_ROOT" ]; then
  gd=$(git -C "$(dirname "$0")" rev-parse --path-format=absolute --git-common-dir) && ws=$(cd "$gd/../.." && pwd) ||
    { echo "cannot find the main checkout; set FOXGLOVE_WORKTREES" >&2; exit 1; }
  WT_ROOT=$ws/worktrees
fi
WT_ROOT=$(cygpath -u "$WT_ROOT" 2>/dev/null || echo "$WT_ROOT")
LOGS=${MERGE_PR_LOGS:-$WT_ROOT/.merge-logs}
mkdir -p "$LOGS"
cd "$WT_ROOT/$wt" || {
  echo "no worktree $WT_ROOT/$wt"
  echo "make it once: git worktree add --detach $WT_ROOT/$wt origin/$base"
  exit 1
}
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$WT_ROOT/target-${wt#fox-}}

br=$(gh pr view "$n" --repo $R --json headRefName --jq .headRefName)
pb=$(gh pr view "$n" --repo $R --json baseRefName --jq .baseRefName)
if [ "$pb" != "$base" ]; then
  echo "#$n base $pb -> $base"
  gh pr edit "$n" --repo $R --base "$base" >/dev/null || exit 1
fi

git fetch -q origin && git checkout -q --detach "origin/$br" || exit 1
if git merge -q --no-edit "origin/$base" 2>&1 | grep -qi conflict; then
  echo "#$n CONFLICT"; git merge --abort; exit 1
fi

if ! timeout 2400 powershell -ExecutionPolicy Bypass -File scripts/check.ps1 > "$LOGS/check-$n.log" 2>&1; then
  echo "#$n CHECK FAILED (log: $LOGS/check-$n.log)"
  grep -E "\.\.\. FAILED|^error" "$LOGS/check-$n.log" | head -4
  exit 1
fi

git push -q origin "HEAD:refs/heads/$br" 2>&1 | grep -v '^remote'
# GitHub computes mergeability after the push; retry a few times on "not mergeable".
# Started by the push, stops on success, at most 5 tries 3 s apart (no-polling rule, #283).
head=$(git rev-parse HEAD)
for try in 1 2 3 4 5; do
  out=$(gh pr merge "$n" --repo $R --squash --match-head-commit "$head" 2>&1) && break
  echo "$out" | grep -qi "not mergeable" || break
  sleep 3
done
echo "$out" | tail -1
st=$(gh pr view "$n" --repo $R --json state --jq .state)
echo "#$n $st"
if [ "$st" = MERGED ] && [ -f scripts/clean-worktrees.ps1 ]; then
  powershell -ExecutionPolicy Bypass -File scripts/clean-worktrees.ps1 -Apply > "$LOGS/clean-$n.log" 2>&1
fi
[ "$st" = MERGED ]
