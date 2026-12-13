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
4. Bump the plugins that lag a new SDK release.
5. Promote `release-candidate` to `release`.
6. Roll the release out.

Run all six steps. The one exception is a train that already left: if `release-candidate` exists, your feature waits on `dev` for the next train, and your work is done. The project's `AGENTS.md` names the machine to run on, the `dev` worktree, the backup remote and the commands for build, smoke tests and rollout.

## Instructions

### 1. Merge your feature to `dev`

Commit your work. Run the tests of what you changed. Merge `dev` into your branch, and fix any conflict there. Merge your branch into `dev` with `--no-ff`, from the project's `dev` worktree.

End the merge message with two trailers. A trailer is a `Key: value` line in the last paragraph of a commit message, which `git log --format='%(trailers)'` reads back. The train reads these two at rollout:

- `Restart:` the running processes that must restart to load your change, such as a service name, or `none` when the change takes effect without a restart.
- `Live-check:` one command that proves your feature works once deployed, and the output that proves it.

### 2. Claim the train by creating the `release-candidate` branch

Create the worktree and the branch in one step: `git worktree add <project>/release-candidate -b release-candidate dev`. The branch exists only while a train runs, so creating it is the claim. If the command fails because the branch exists, the train has left without you: your work is done.

### 3. Validate `release-candidate`

Run the project's release build steps on `release-candidate`, and commit what they change. Run the smoke tests of everything changed since `release`. When the train changes the dev SDK (`core/crates/awm-proto`, `awm-trust`, `awm-plugin-sdk` or the Python gatewayclient), run `scripts/rust-build.sh test -p awm-wire-compat`. It checks that the dev SDK and the newest release speak one wire.

Fix a fault that appears only when features combine on `release-candidate`. Revert a feature that fails on its own with `git revert -m 1 <its merge>`, and tell the user.

### 4. Bump the plugins that lag a new SDK release

The train ships a new SDK release when `release-candidate` holds a `core/sdk/<version>/` folder that `release` lacks. Skip this step on any other train. Bump every lagging plugin on the same train (sdk-flat).

1. Check that the tag `sdk-v<version>` exists and points at the commit that added the folder. The release's author tags it on committing the release, before the train (`scripts/sdk-release.sh`). The smoke tests of § 3 fail while the folder differs from its tag. Never move the tag to make them pass: a release is never rewritten.
2. Run `scripts/sdk-bump.sh <version>`. It moves every plugin to the new release and prints each file it changed.
3. Build every bumped plugin and run its tests. Send the all-plugin rebuild through outsource.
4. Restore the files of each plugin that fails, so it keeps its old pin. Name it in your report to the user. A release freezes the shared crates with the SDK, so each plugin moves alone.
5. Rerun the release build steps of § 3, and commit what they change.
6. Run `scripts/sdk-active.sh --prune`, and commit. It deletes each release no plugin pins any more.

### 5. Promote `release-candidate` to `release`

- a. Note the `release` sha, then fast-forward `release` to `release-candidate`.
- b. Push `release` and any new `sdk-v*` tag to its backup remote. Never force.
- c. Merge `release-candidate` into `dev`, from the `dev` worktree.
- d. Collect the `Restart:` trailers from the noted sha to `release`. Take their union. Drop `none` when anything else is named.
- e. Free the train: remove the `release-candidate` worktree, then delete the branch from the `dev` worktree.

### 6. Roll the release out

Run the project's rollout on the current `release` head, with the restart list from step 5. Run each `Live-check:` trailer from the same range. When a target fails, read its log, fix the cause and rerun the rollout. Repeat until every target succeeds.
