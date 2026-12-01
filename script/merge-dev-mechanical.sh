#!/usr/bin/env bash
# merge-dev-mechanical.sh BRANCH [BASE]: merge BASE (default origin/dev)
# into BRANCH when the only conflicts are in files a machine can resolve,
# and push the result to origin/BRANCH.
#
# Entry point: run by the thread that owns a pull request the sync-prs
#   workflow labelled `conflicts-with-dev`, as that thread, so the push
#   starts CI as any push of its own does. The workflow itself pushes
#   nothing (aloelite #81). With NO_PUSH=1 the merge is left committed in
#   the checkout instead.
#
# Configurable:
#   REGENERATE  rebuilt from the merged manifests: dev's copy, then cargo
#               adds what this branch's manifests need on top
#   UNION       append-only files; both sides are kept
#
# Fan-out, by exit status:
#   0  merged, resolved and pushed
#   3  a conflict outside REGENERATE and UNION; nothing pushed, and the
#      first such path is printed. That is code two pull requests both
#      changed, for the threads to sequence, not for a script to guess.
#   other  the merge or a push failed
set -euo pipefail

REGENERATE=(Cargo.lock)
UNION=(.claude/log.md)

branch=$1
base=${2:-origin/dev}

# depth: classify, merge, resolve

in_list() { local x=$1; shift; for y in "$@"; do [ "$x" = "$y" ] && return 0; done; return 1; }

# A branch on origin, or (to try a pair by hand) any local commit.
git fetch -q origin "$branch" 2>/dev/null || true
if git rev-parse -q --verify "origin/$branch^{commit}" >/dev/null; then start=origin/$branch; else start=$branch; fi
git checkout -q -B "merge-dev/tmp" "$start"
files=$(git merge-tree --write-tree --name-only --no-messages HEAD "$base" | tail -n +2 | sed '/^$/d' || true)
while IFS= read -r f; do
  [ -n "$f" ] || continue
  in_list "$f" "${REGENERATE[@]}" || in_list "$f" "${UNION[@]}" || { echo "$f"; exit 3; }
done <<< "$files"

git merge --no-edit --no-ff "$base" >/dev/null 2>&1 || true
while IFS= read -r f; do
  [ -n "$f" ] || continue
  if in_list "$f" "${UNION[@]}"; then
    git show ":2:$f" > "$f.ours"; git show ":1:$f" > "$f.base"; git show ":3:$f" > "$f.theirs"
    git merge-file --union "$f.ours" "$f.base" "$f.theirs"
    mv "$f.ours" "$f"; rm -f "$f.base" "$f.theirs"
  else
    git checkout --theirs -- "$f"
    cargo metadata --format-version 1 >/dev/null
  fi
  git add "$f"
done <<< "$files"
git -c core.editor=true commit --no-edit -q
[ "${NO_PUSH:-}" = 1 ] || git push -q origin "HEAD:refs/heads/$branch"
