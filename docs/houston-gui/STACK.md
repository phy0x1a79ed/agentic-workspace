# Houston GUI redesign: stack

Goal: redesign Houston's GUI, walked through screen by screen with Tony. Decisions go in `docs/houston-gui/DECISIONS.md`. Earlier decisions are in `docs/harness-chat/DECISIONS.md`, and the interfaces are in `docs/harness-chat/API.md`.

## Current

events-files

## Waiting on the user

- events-files: where questions, approvals and plans live once the tab becomes Exhibits.

## Preferences

- 2026-12-21: Tony guides the design. Propose or change nothing before he has walked through it.
- 2026-12-21: One question per message, in plain chat text, short enough for a phone.
- 2026-12-21: "no outlines unless needed", as a general rule for every view.
- 2026-12-21: Iterate each view as a mock artifact before any build. The source is `docs/houston-gui/mock/index.html`, shown at https://claude.ai/artifact/NeHAfwzAVUzaByfCXRpGEp

## Stack

- walkthrough: "redesign the GUI? I will walk through it with them"
  - events-files: "lets just drop file browser, diff, and terminal (move terminal to somewhere else that's global and have an "open terminal in workspace" button in status." The Events and Files tabs become one Exhibits screen. Not mocked yet. The support session's topic events/organization (`docs/harness-chat/STACK.md`) moves here and to awm/exhibits. Tony on this session's part: it "continues with the supporting infrastructure around".
    - questions: where questions, approvals and plans go.
    - terminal: the global place for the terminal, and the button in Status.
  - quota-rule: "Can it be smarter and factor in weekly trends?" The rule is in `DECISIONS.md`. It needs a change in `core/plugins/telemetry/src/quotas.rs` when the build starts.
  - bars-hide: "Top and bottom search and tabs bars should hide." Covers Chrome's address bar and the home tabs. The page scrolls inside itself, so Chrome never hides its bar.
- desktop: "At the end of all this, we can make a pass at the desktop versions too."

## Workers

These are sessions Tony drives himself, not workers of this one.

- awm/exhibits (`exhibits/design`): how the Exhibits screen works, and the information representation behind it.
- awm/feat-dataviz (`dataviz/standard`): the templates for each exhibit.

## Closed

- typing-space
- plus-share
- chat-bars
- status-view
