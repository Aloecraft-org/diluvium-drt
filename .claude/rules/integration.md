# Integration branch

Pull requests from parallel runs meet on `dev`, not on `main`. The owner
merges `dev` into `main`, one pull request per batch. That merge is the
owner's review of everything the batch carries; no CI check stands in
for it. This file belongs to this repo, not to technoproj.

## Branches

- `main`: what the owner merged. Every merge cuts a `-dev.N` build.
- `dev`: the integration branch. Nothing releases from it. CI runs on
  every pull request into it and in its merge queue
  (`.github/rulesets/dev.json`).
- A run's branch: from `dev`, the name operating.md step 5 gives.

## A run's pull request

- Base `dev`. Two exceptions target `main` and wait for the owner:
  a pull request that changes an owner path (`owner_paths` in
  `doc/lockstep/authority.yaml`), PROPOSAL pull requests among them,
  and a change the owner asks to reach `main` on its own (a hotfix).
  Once either merges, `main` is merged into `dev` the same day.
- A pull request that needs another open one: a draft, based on that
  one's branch, saying so in its first line. Its base moves to `dev`
  when the lower one merges.
- Changelog bullets go in a fragment of its own, `changelog.d/<name>.yaml`.

## Merging into dev

- The operator puts a pull request into `dev`'s merge queue (auto-merge)
  when it is ready and its checks pass. The queue tests it on top of the
  ones ahead and merges it only if that passes.
- A conflict with `dev` is fixed on the pull request's branch by merging
  `dev` into it. Never rebase or force-push a branch with a pull request.

## dev to main

- The operator opens one pull request from `dev` to `main` when a batch
  is ready or before a release, listing each pull request it carries.
  The owner reviews and merges it with a merge commit, never a squash,
  so `dev` stays an ancestor of `main`.
- Release preparation (folding the fragments, the entry's status) is a
  pull request into `dev` like any other, and the `dev` to `main` pull
  request that carries it is the release commit.
