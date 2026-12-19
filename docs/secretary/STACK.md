# Secretary: interview stack

## Purpose & Contents

This file holds the open state of the depth-first interview for Tony's personal helper agent. Closed decisions go to `docs/secretary/DECISIONS.md`.

## Goal

Tony, 2026-12-17: "I want like a special persistent agent for me that could act on my behalf if I asked it to." and "bring everything up to the final decision so that I can send and do stuff with a click."

## Current

accounts

## Waiting on the user

- Tony renews mizar's Claude sign-in by hand between 2026-12-19 and 2026-12-22, because `credentials` will not exist by then. He was told on 2026-12-17.

## Preferences

- 2026-12-18: leave an out-of-scope detail out entirely. "out of scope. out of mind. other wise it becomes, "oh, here is a detail but please ignore it""
- 2026-12-17: depth-first interview. "Let's just DFS interview and scope this out for now."
- 2026-12-17: "We don't have to be too stringent on the mechanisms", because Houston may bring new approval systems.
- From the Houston interview, 2026-12-17: ask in plain text with options A, B, C. Never use the question tool, because he reads on his phone.
- 2026-12-17: the conversation rules are for the skill, not for this interview. "You keep doing you."

## Stack (top first)

- accounts: "I want this to be plugged in to everything that I can plug into." He named UBC mail, Google Calendar, Slack and Wealthsimple. Text messages: his phone is unknown.
  - texts: his phone is Android. He wants search only, with no sending. "it should be able to search at least. send can be off the table." Asked: A, Google Messages in alcor's browser, copied now and then into a private store (recommended, covers RCS), or B, a backup app that saves texts to Google Drive.
  - WhatsApp: no official API reads personal chats. Asked whether he uses it.
- watching: "help me keep track of key events and help me schedule"
  - Wealthsimple: "I kind of don't want to watch stocks every day because it's bad for my heart." Proposed: no daily moves, only things to act on or things that are wrong.
- memory: what it keeps between conversations, and where.
- sight: "Absolutely everything." Includes private projects. Open: who can read its transcripts.
- distance: "there will maybe be like multiple models running this, just so there can be some distance between things like email and all the power."
  - Proposed: the helper runs under its own system account or container on mizar, so a session that runs as `tony` cannot read its files and passwords.
  - Proposed: a reader model with no power handles mail and other outside text, and passes a summary to the model that can act.
- name: "I want like a real person name."
- order: how it ships beside the Houston build.
- conversation: "some mechanism which probably involves like a skill among other infrastructure to allow conversations", with "no long essays", "knowing when to talk, knowing when I've finished saying what I needed to say, taking turns". Other agents reuse it. He uses it "mostly from like when I'm driving", and this agent pilots it.
  - Houston's voice decision covers speech to text that Tony checks before he sends it. It has no speech out and no hands-free turn taking.
  - Tony, 2026-12-17: "Let's do the conversation skill at the end."
  - Proposed: two parts. A manners skill that any agent can load, and turn timing built into what carries the voice.
  - Tony, 2026-12-17: "I think I want voice to work through Discord." Discord's app keeps a call going with the screen locked. Not tested: a bot that talks in a voice channel.
  - Open: how he talks in the car. A: a voice mode in the Houston page (recommended first). B: a phone call to the agent. C: typed chat only, with the manners skill.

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

Both started on 2026-12-18 from commit e892af2a of project `authenticator`, with the same prompt. Each reports to this session when done. Judging follows `briefs/authenticator.md` § Tests and judging.

- `authenticator/opus`: Opus, medium, session cce7dcf8d766534e51b02064860d892183.
- `authenticator/astra`: gpt-6.3-astra, medium, session cx01a28cca0b3b7902a60600abb1181f11.
- The tests pass on a model build and catch 31 broken ones (`awm/acceptance/selfcheck` in scope `feat-acceptance`). The project has no backup remote yet.

## Closed

- gate, action-window, peers, passwords, handles, authenticator, sign-ins, purchases
