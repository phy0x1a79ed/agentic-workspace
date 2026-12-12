---
name: release-train
description: Take finished work live. Load it when your feature works and its tests pass. Merges the feature to dev, then runs the release train that moves dev through a release candidate to release and its deploy targets.
---

# Release train

## Purpose & Contents

This skill takes a feature from its branch to where it runs, through `dev` and a release train.

## Overview

1. Merge your feature to `dev`.
2. Claim the train by creating the `release-candidate` branch.
3. Validate `release-candidate`.
4. Promote `release-candidate` to `release`.
5. Roll the release out.

Run all five steps. The one exception is a train that already left: if `release-candidate` exists, your feature waits on `dev` for the next train, and your work is done. The project's `AGENTS.md` names the machine to run on, the `dev` worktree, the backup remote and the commands for build, smoke tests and rollout.

## Instructions

### 1. Merge your feature to `dev`

Commit your work. Run the tests of what you changed. Merge `dev` into your branch, and fix any conflict there. Merge your branch into `dev` with `--no-ff`, from the project's `dev` worktree.

End the merge message with two trailers. A trailer is a `Key: value` line in the last paragraph of a commit message, which `git log --format='%(trailers)'` reads back. The train reads these two at rollout:

- `Restart:` the running processes that must restart to load your change, such as a service name, or `none` when the change takes effect without a restart.
- `Live-check:` one command that proves your feature works once deployed, and the output that proves it.

### 2. Claim the train by creating the `release-candidate` branch

Create the worktree and the branch in one step: `git worktree add <project>/release-candidate -b release-candidate dev`. The branch exists only while a train runs, so creating it is the claim. If the command fails because the branch exists, the train has left without you: your work is done.

### 3. Validate `release-candidate`

Run the project's release build steps on `release-candidate`, and commit what they change. Run the smoke tests of everything changed since `release`.

Fix a fault that appears only when features combine on `release-candidate`. Revert a feature that fails on its own with `git revert -m 1 <its merge>`, and tell the user.

### 4. Promote `release-candidate` to `release`

- a. Note the `release` sha, then fast-forward `release` to `release-candidate`.
- b. Push `release` to its backup remote. Never force.
- c. Merge `release-candidate` into `dev`, from the `dev` worktree.
- d. Collect the `Restart:` trailers from the noted sha to `release`. Take their union. Drop `none` when anything else is named.
- e. Free the train: remove the `release-candidate` worktree, then delete the branch from the `dev` worktree.

### 5. Roll the release out

Run the project's rollout on the current `release` head, with the restart list from step 4. Run each `Live-check:` trailer from the same range. When a target fails, read its log, fix the cause and rerun the rollout. Repeat until every target succeeds.
