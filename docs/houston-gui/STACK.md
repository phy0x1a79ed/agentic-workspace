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
  - chat-bars: "The stacked top bars. This needs to be easier to view events, status, and go back. The retire button does not need to be always shown." Mocked as one floating row. The name opens Status, Events and Files have buttons, all three are sheets over the chat, and Retire is at the end of Status. The row hides on scroll down.
  - typing-space: "The typing space is awkward on mobile. Lots of wasted space." One line at rest, and full width with a button row "as soon as the message doesn't fit 1 line". Share, clear, voice and send. Six lines, then it scrolls. Mocked, not accepted yet.
  - plus-share: "function more like a share to a chat like discord and we chat". A panel of labelled buttons in the keyboard's place. A website cannot list recent photos. Mocked, not accepted yet.
  - bars-hide: "Top and bottom search and tabs bars should hide." Covers Chrome's address bar and the home tabs. The page scrolls inside itself, so Chrome never hides its bar.
- desktop: "At the end of all this, we can make a pass at the desktop versions too."

## Workers

None.

## Closed

None.
