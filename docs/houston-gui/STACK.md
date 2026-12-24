# Houston GUI redesign: stack

Goal: redesign Houston's GUI, walked through screen by screen with Tony. Decisions go in `docs/houston-gui/DECISIONS.md`. Earlier decisions are in `docs/harness-chat/DECISIONS.md`, and the interfaces are in `docs/harness-chat/API.md`.

## Current

None. The redesign is live. Tony used the chat, sessions, Systems, terminal and dictation on it. Not yet tried on the live page: "Seed new session" and `basic continue`, an answer to a question exhibit, a start on Codex or DeepSeek, and the quota forecast on real past weeks.

## Waiting on the user

- Whether mizar's two backups are meant to be off. Both are off, and the last run, on 2026-11-05, failed. Services shows it.
- Which other settings go in Models.

## Preferences

- 2026-12-21: Tony guides the design. Propose or change nothing before he has walked through it.
- 2026-12-21: One question per message, in plain chat text, short enough for a phone.
- 2026-12-21: "no outlines unless needed", as a general rule for every view.
- 2026-12-21: Iterate each view as a mock artifact before any build. The source is `docs/houston-gui/mock/index.html`, shown at https://claude.ai/artifact/NeHAfwzAVUzaByfCXRpGEp
- 2026-12-23: Keep replies short. Tony has the mock's link, so do not send it again.
- 2026-12-23: Tony comments on the mock itself. A comment's anchor can be wrong, so read which control he means. Fix, update the artifact, reply, resolve, commit and push.
- 2026-12-23: "can we have a live mock, tehn a place/card/main prop for each view?", "with some indicator or flow as to how navigation works between each". "the mock pages need to be larger and not images so that I can point to things and edit them". The mock is a board with one full-size live phone per view, by level, with arrows for the taps. `mount` makes a phone from the template, and its parts are named by an `i` attribute, so that no id occurs twice. Add each new view to `LEVELS` and `FLOW`. A phone in use keeps its state across an update, so extend `snap` and `restore` when a view gains state.
- 2026-12-23: "rather than a card, make this a full width space with toip and bottom bars". Applied to every page: full width in the shade of the chat, between two bars in the shade of the message box. "the live button should look like a tab, connected to the content space itself": the open view's button hangs from the page in its shade. A confirm is a speech bubble that points at its button.

## Stack

- exhibits: how each exhibit looks inside waits for exhibits/design and dataviz/standard. Until then a shown file or document opens in the plain viewer.
- welcome-lines: fresh lines for the New page, written once a day by the local model. The page picks from a fixed set filled with live facts.

## Workers

These are sessions Tony drives himself, not workers of this one.

- awm/exhibits (`exhibits/design`): how the Exhibits screen works, and the information representation behind it.
- awm/feat-dataviz (`dataviz/standard`): the templates for each exhibit.

## Closed

- typing-space
- plus-share
- chat-bars
- status-view
- mic
- sessions-wheel, with its topics parents, meaning and order
- systems, with usage-tab and quota-rule
- new-session
- exhibits-screen, with questions, plan-mode and terminal
- desktop
