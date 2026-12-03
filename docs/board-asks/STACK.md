# board-asks — interview stack

Goal: an agent's ask on the Trilium board gets done from the board — its links can be opened and copied, and an approval delivers what it promised.
Decisions: docs/board-asks/DECISIONS.md

## Current
- links-clickable

## Waiting on the user
- links-clickable: how a URL in an ask should show on the board

## Preferences

## Stack
- links-clickable — "agent vnc links are not obvious... and I cant click or copy the link on trillium"
- approval-fulfils — "doing the approval doesnt actually fullfill the request" (browser_signin approved 01:22, agent still asked Tony to sign in via raw VNC URL)
  - survey: approval is a no-op grant (approver.rs grant(), no browser_signin branch; nothing checks it). signin raises the seat window and returns {request_id, viewer} to the agent only; approval_wait returns status only. Viewer URL never reaches the request record, modal (vault.js pageApprove) or board. Summary reads as "do this for me" but asks Tony to act.

## Workers
(none)

## Closed
