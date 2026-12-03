# board-asks — interview stack

Goal: an agent's ask on the Trilium board gets done from the board — its links can be opened and copied, and an approval delivers what it promised.
Decisions: docs/board-asks/DECISIONS.md

## Current
- approval-fulfils

## Waiting on the user
- approval-fulfils: should sign-in be an ask, not an approval; which other kinds are fake

## Preferences

## Stack
- approval-fulfils — "doing the approval doesnt actually fullfill the request"; "some approvals arent actually approvals, the signing doesnt do anything" (browser_signin approved 01:22, agent still asked Tony to sign in via raw VNC URL)
  - survey: approval is a no-op grant (approver.rs grant(), no browser_signin branch; nothing checks it). signin raises the seat window and returns {request_id, viewer} to the agent only; approval_wait returns status only. Viewer URL never reaches the request record, modal (vault.js pageApprove) or board. Summary reads as "do this for me" but asks Tony to act.
  - kinds survey: REAL = admin_ssh, browser_profile, productivity_session, browser_desktop_session, plugin_commits, service_window, device_enrol. HUMAN-TASK = browser_signin, vault_hold (backup.py:215, alert; nothing checks). NO-OP unwired = trust_raise (verifier exists, reflection passes None), invite (no verifier, no caller).
- ask-history — "also need history of asks"

## Workers
- links worker: landed d0058fbd (node --check ok; no pytest on mizar, not tried in Trilium, not deployed)

## Closed
- links-clickable
