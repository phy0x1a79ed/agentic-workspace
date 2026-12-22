# Houston GUI redesign: stack

Goal: redesign Houston's GUI, walked through screen by screen with Tony. Decisions go in `docs/houston-gui/DECISIONS.md`. Earlier decisions are in `docs/harness-chat/DECISIONS.md`, and the interfaces are in `docs/harness-chat/API.md`.

## Current

chat-bars

## Waiting on the user

- chat-bars: what Tony thinks of the mock.

## Preferences

- 2026-12-21: Tony guides the design. Propose or change nothing before he has walked through it.
- 2026-12-21: One question per message, in plain chat text, short enough for a phone.
- 2026-12-21: "no outlines unless needed", as a general rule for every view.
- 2026-12-21: Iterate each view as a mock artifact before any build. The source is `docs/houston-gui/mock/index.html`, shown at https://claude.ai/artifact/NeHAfwzAVUzaByfCXRpGEp

## Stack

- walkthrough: "redesign the GUI? I will walk through it with them"
  - chat-bars: "The stacked top bars. This needs to be easier to view events, status, and go back. The retire button does not need to be always shown." Mocked as one floating row. The name opens Status, Events and Files have buttons, all three are sheets over the chat, and Retire is at the end of Status. The row hides on scroll down. Second round: "session title, then model and effort as sub title. Context and quota can be thin bars with different colours. Click for label". The quota bar shows the used part, then a paler part to where the last 24 hours' pace lands at the reset, red when that passes 100%. Tony: "That works. Can it be smarter and factor in weekly trends? can the bars be stacked?" Stacked, context over quota. Proposed rule: compare the last 24 hours with the same 24 hours of past weeks, then scale the usual rest of the week by that ratio. Today's `quotas` (`core/plugins/telemetry/src/quotas.rs`) weights only the coming day by the weekly pattern, so a quiet Sunday reads as too slow. The rule needs a change there. Third round: "The 2 buttons. Can we make it 1that does a drop down to select the other views? Can this expand the top bar down fully and offer preview cards? Then I can retire in 2 clicks." One arrow button with the count of waiting events pulls the bar down over the screen. It shows a card each for Events, Status and Files, and Retire. A card opens its view. Back goes up one level and the arrow goes to the chat. Retire asks nothing and gives 5 seconds to undo. This replaces the sheets.
  - tab-views: "We should also redesign each tab"
    - events-view: the support session holds an open topic, events/organization, on the name of Events, its overlap with Files, HTML artifacts in Events, and whether Files should leave the session's scope (`docs/harness-chat/STACK.md` on `dev`). Ask Tony where it continues.
    - status-view: "status should be the first card." "a thin clickable region with each sections name on the right would work for tabs." "model and effort are redundant. the bars have information that shouldnt be collapsed in the full status page." "expand and collapse should preserve state." Mocked: Status card first, a strip of view names on the right, the page opens with context and quota in full, no model line.
    - files-view
  - bars-hide: "Top and bottom search and tabs bars should hide." Covers Chrome's address bar and the home tabs. The page scrolls inside itself, so Chrome never hides its bar.
- desktop: "At the end of all this, we can make a pass at the desktop versions too."

## Workers

None.

## Closed

- typing-space
- plus-share
