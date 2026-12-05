# board-asks — interview stack

Goal: an agent's ask on the Trilium board gets done from the board — its links can be opened and copied, and an approval delivers what it promised.
Decisions: docs/board-asks/DECISIONS.md

## Current
- deploy (waiting on Tony)

## Waiting on the user
- deploy: go-ahead to run the release train (operations + gateway + browser/productivity/browser-desktop + trilium board together)

## Preferences

## Stack
- deploy — release train for feat/board-asks; old window grants stop verifying, so sessions holding profile/productivity/desktop grants get asked again
- followups — from the build worker: make_trust_vectors.py imports gone awm.cch; grantlib vectors still use trust_raise as a sample kind; Python admin_cert sends comma-joined node (approver refuses, pre-existing); stale docs: docs/redux/drafts, docs/redux-review, docs/plugin-redux/ports/awm-trust.md, docs/redux/fleet.md

## Workers
(none)

## Closed
- links-clickable
- approval-fulfils
- ask-history
