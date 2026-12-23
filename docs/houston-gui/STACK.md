# Houston GUI redesign: stack

Goal: redesign Houston's GUI, walked through screen by screen with Tony. Decisions go in `docs/houston-gui/DECISIONS.md`. Earlier decisions are in `docs/harness-chat/DECISIONS.md`, and the interfaces are in `docs/harness-chat/API.md`.

## Current

home

## Waiting on the user

- home: what Tony thinks of the two overviews in the mock.
- events-files: waits for exhibits/design and dataviz/standard. Tony, 2026-12-22: "I think we can wait for the other sessions and move on to the home page".

## Preferences

- 2026-12-21: Tony guides the design. Propose or change nothing before he has walked through it.
- 2026-12-21: One question per message, in plain chat text, short enough for a phone.
- 2026-12-21: "no outlines unless needed", as a general rule for every view.
- 2026-12-21: Iterate each view as a mock artifact before any build. The source is `docs/houston-gui/mock/index.html`, shown at https://claude.ai/artifact/NeHAfwzAVUzaByfCXRpGEp

## Stack

- walkthrough: "redesign the GUI? I will walk through it with them"
  - events-files: "lets just drop file browser, diff, and terminal (move terminal to somewhere else that's global and have an "open terminal in workspace" button in status." The Events and Files tabs become one Exhibits screen. Not mocked yet. The support session's topic events/organization (`docs/harness-chat/STACK.md`) moves here and to awm/exhibits. Tony on this session's part: it "continues with the supporting infrastructure around".
    - questions: "so all are exhibits". "questions maybe mark key decisions and should be added to teh overall exhibit view. Id be permissive and place approvals there too as part of the journey that produced the outcome of that session. just need to be careful that when the agent doesnt need it, the infrastructure doesnt get in the way." A session with no exhibits has no Exhibits button.
      - Tony, 2026-12-23: "do the notification dot with number on drop down button. do not have a banner above text entry for questions. I think agents should also be able to withdraw questions if they become answered. The question basic tool should be clear that it gets echoed in chat so the agent doesnt have to echo it themselves. Goal here is have questions/decisions async so that the agent can continue working, but not disrupt natural conversation".
      - Mocked: Houston puts each question in the chat as one line. A tap opens Exhibits at that question. An answered or withdrawn one shows the whole question with the outcome under it. Tony, 2026-12-23: "these should open the exhibits viewer to the question rather than expand here. when anwered these should be filled in so that the chat can read consistently".
      - For the build: `basic withdraw` exists. The text of `basic ask` (`core/plugins/houston/src/basic.rs`) must say that Houston shows the question in the chat, so the agent does not repeat it, and that the agent withdraws a question that the chat has answered.
    - plan-mode: "I dont actually ever press the button, I think I always just tell agents through text." The button leaves the share panel. It was also the only way to drop a plan, so Drop goes beside Approve.
    - harness-logo: "Can I get a logo for each harness to the left of the model name?" Mocked.
    - terminal: the global place for the terminal, and the button in Status.
  - mic: "claude.ai has some indicator for audio signal and words are streamed in. they are italics at first to indicate that it is STT. also, STT messages get a custom mic marker (does the agent see this?)" Mocked: a moving sound level, italic words that turn plain on stop, and a small mic on a dictated message. The live page streams the words and has the sound level already, but not the italics or the marker. A textarea cannot show italics in part, so the build shows a text layer in its place while recording. Asked: whether the agent is told that a message was dictated.
  - home: "the main page should be tabs of different overviews, which is the session tree, and machines. I dont think events are productive here." "I can only think of sessions (tree) and the machines including services and health, etc." Mocked: a bottom bar holds Sessions, New and Machines. Search and settings are at the top. Asked: whether usage, with the weekly quotas, is a third overview. The tree keeps its rows and gains a harness logo and a state line. Machines opens with what is wrong, then one row per machine, then Services and Connections folded. Each machine has the global terminal. The ring view of the tree is not in the mock.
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
