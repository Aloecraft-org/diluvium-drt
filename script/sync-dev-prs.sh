#!/usr/bin/env bash
# sync-dev-prs.sh: keep open pull requests into dev mergeable as dev moves.
#
# Entry points:
#   script/sync-dev-prs.sh                 every open same-repo PR into dev
#                                          (needs GH_TOKEN, GITHUB_REPOSITORY)
#   script/sync-dev-prs.sh --try HEAD BASE merge BASE into HEAD in the
#                                          current checkout, resolving what is
#                                          mechanical; no fetch, no push
#                                          (what the test below and a person
#                                          checking a pair use)
#
# Configurable:
#   REGENERATE  files rebuilt from the merged tree instead of merged by hand
#   UNION       append-only files whose two sides are both kept
#
# Fan-out, per pull request:
#   merges clean        left alone; the merge queue tests it on top of dev
#   conflicts only in
#   REGENERATE / UNION  dev merged in, those files resolved, pushed, and its
#                       CI dispatched (a GITHUB_TOKEN push starts no
#                       pull_request run, a workflow_dispatch does)
#   any other conflict  left alone and named in the job summary: two pull
#                       requests changing the same code is for the threads
#                       to sequence, not for a script to guess
set -euo pipefail

REGENERATE=(Cargo.lock)
UNION=(.claude/log.md)

# depth: classify and resolve one merge

in_list() { local x=$1; shift; for y in "$@"; do [ "$x" = "$y" ] && return 0; done; return 1; }

# Prints the conflicted paths of merging $2 into $1, one per line; nothing
# when the merge is clean.
conflicts() {
  git merge-tree --write-tree --name-only --no-messages "$1" "$2" | tail -n +2 | sed '/^$/d' || true
}

# Merges BASE into the checked-out HEAD. Exit 0: merged and committed.
# Exit 2: clean, nothing done. Exit 3: a conflict outside the lists,
# nothing done.
try_merge() {
  local base=$1 files f
  files=$(conflicts HEAD "$base")
  [ -n "$files" ] || return 2
  while IFS= read -r f; do
    in_list "$f" "${REGENERATE[@]}" || in_list "$f" "${UNION[@]}" || { echo "$f"; return 3; }
  done <<< "$files"
  git merge --no-edit --no-ff "$base" >/dev/null 2>&1 || true
  while IFS= read -r f; do
    if in_list "$f" "${UNION[@]}"; then
      git show ":2:$f" > "$f.ours"; git show ":1:$f" > "$f.base"; git show ":3:$f" > "$f.theirs"
      git merge-file --union "$f.ours" "$f.base" "$f.theirs"
      mv "$f.ours" "$f"; rm -f "$f.base" "$f.theirs"
    elif [ "$f" = Cargo.lock ]; then
      # dev's lock, then cargo adds what this branch's manifests need on top.
      git checkout --theirs Cargo.lock
      cargo metadata --format-version 1 >/dev/null
    fi
    git add "$f"
  done <<< "$files"
  git -c core.editor=true commit --no-edit -q
}

if [ "${1:-}" = --try ]; then
  git checkout -q --detach "$2"
  set +e; try_merge "$3"; rc=$?; set -e
  exit $rc
fi

# depth: every open pull request into dev

: "${GITHUB_REPOSITORY:?}" "${GH_TOKEN:?}"
summary=${GITHUB_STEP_SUMMARY:-/dev/stdout}
git fetch -q origin dev
echo "### Open pull requests into dev" >> "$summary"
# fd 3, so nothing in the loop can read the list off stdin.
while read -r num ref <&3; do
  git fetch -q origin "$ref"
  git checkout -q -B "sync/$num" "origin/$ref"
  set +e; out=$(try_merge origin/dev); rc=$?; set -e
  case $rc in
    0) git push -q origin "HEAD:$ref"
       gh workflow run ci.yml --ref "$ref"
       echo "- #$num: dev merged in, mechanical files resolved, CI dispatched" >> "$summary" ;;
    2) echo "- #$num: merges cleanly" >> "$summary" ;;
    3) git merge --abort 2>/dev/null || true
       echo "- #$num: conflicts with dev in \`$out\` (and maybe more): code overlap, left for its thread" >> "$summary" ;;
    *) echo "- #$num: the merge failed ($rc)" >> "$summary"; exit $rc ;;
  esac
done 3< <(gh api "repos/$GITHUB_REPOSITORY/pulls?state=open&base=dev&per_page=100" \
  --jq ".[] | select(.head.repo.full_name == \"$GITHUB_REPOSITORY\") | \"\(.number) \(.head.ref)\"")
