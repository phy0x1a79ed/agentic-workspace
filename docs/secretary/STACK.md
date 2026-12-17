# Secretary: interview stack

## Purpose & Contents

This file holds the open state of the depth-first interview for Tony's personal helper agent. Closed decisions go to `docs/secretary/DECISIONS.md`.

## Goal

Tony, 2026-12-17: "I want like a special persistent agent for me that could act on my behalf if I asked it to." and "bring everything up to the final decision so that I can send and do stuff with a click."

## Current

action-window

## Waiting on the user

- action-window: who may put an action in the window. A: only the helper. B: any trusted session (recommended). Asked 2026-12-17.

## Preferences

- 2026-12-17: depth-first interview. "Let's just DFS interview and scope this out for now."
- 2026-12-17: "We don't have to be too stringent on the mechanisms", because Houston may bring new approval systems.
- From the Houston interview, 2026-12-17: ask in plain text with options A, B, C. Never use the question tool, because he reads on his phone.
- 2026-12-17: short, conversational messages. He often talks to agents while driving.

## Stack (top first)

- action-window: "It would show me the text, and then I would hit OK or reject. And on OK, it would pipe that through to the correct channel." It is editable, with attachments and emoji reactions.
- conversation: "some mechanism which probably involves like a skill among other infrastructure to allow conversations", with "no long essays", "knowing when to talk, knowing when I've finished saying what I needed to say, taking turns". Other agents reuse it. He uses it "mostly from like when I'm driving", and this agent pilots it.
  - Houston's voice decision covers speech to text that Tony checks before he sends it. It has no speech out and no hands-free turn taking.
- passwords: "we probably need a password manager, honestly. It's got to move off of Google. Currently all my passwords live in Chrome."
- sign-ins: "Please, do this sign in for me with that agent"
- purchases: "can you help me buy peanuts on Amazon? ... bring it all the way up, and then I just do one approval and it goes through." and "buying stays off. That's reasonable."
  - Read as: it never orders unprompted, and only his click places an order. Stated to him 2026-12-17, not yet confirmed.
- accounts: "I want this to be plugged in to everything that I can plug into." He named UBC mail, Google Calendar and Slack. Text messages: his phone is unknown.
- watching: "help me keep track of key events and help me schedule"
- memory: what it keeps between conversations, and where.
- sight: "Absolutely everything." Includes private projects. Open: who can read its transcripts, and how text from strangers reaches it.
- name: "I want like a real person name."
- order: how it ships beside the Houston build.

## Facts found

- Houston is designed in `projects/awm/harness-chat/docs/harness-chat/`. Its Events module holds questions, plans, products and approvals. One passkey tap unlocks actions until one hour after the last.
- The standing rule "no agent sends as Tony" is `docs/redux/channels.md` R127. Tony relaxed it for this agent alone on 2026-12-17.
- `social` reads one Gmail account by IMAP on request, and Slack, Teams and Discord through alcor's browser on request. It saves drafts and stages files. It has no send verb, and nothing watches for new mail.
- The Google Drive token has the Drive scope only. No calendar, text message or UBC mail connector exists.
- No purchase check was found in the browser plugin. A trusted session with Tony's Chrome profile can click any button.
- A trusted session's transcript is searchable by other sessions. Only a session with a grant carries the notice that hides it (`core/plugins/social/src/own/mod.rs`).
- `pick_login` fills a login saved in alcor's Chrome without showing the password. It works on alcor only.
- Nine past sign-in requests in mizar's transcripts cover seven places. Codex, ByteDance, Fab and DeviantArt needed a credential. The UBC password reset, rigel's login screen and a game install on capella needed Tony himself. The usual blocker was a missing or wrong saved password.

## Workers

None is running.

## Closed

- gate
