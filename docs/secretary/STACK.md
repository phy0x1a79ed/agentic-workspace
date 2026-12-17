# Secretary: interview stack

## Purpose & Contents

This file holds the open state of the depth-first interview for Tony's personal helper agent. Closed decisions go to `docs/secretary/DECISIONS.md`.

## Goal

Tony, 2026-12-17: "I want like a special persistent agent for me that could act on my behalf if I asked it to." and "bring everything up to the final decision so that I can send and do stuff with a click."

## Current

passwords

## Waiting on the user

- passwords: may `credentials` fill a payment card. A: yes, one card, each use needs his OK (recommended). B: no, the helper stops at the payment page. Asked 2026-12-17.
- passwords: API keys. Proposed: `credentials` holds keys as a second kind of entry, and gives a key only to the program on the node that needs it, never to an agent. Each node gets its own OpenRouter key with a spending limit. Stated 2026-12-17, not yet confirmed.
- Tony renews mizar's Claude sign-in by hand between 2026-12-19 and 2026-12-22, because `credentials` will not exist by then. He was told on 2026-12-17.

## Preferences

- 2026-12-17: depth-first interview. "Let's just DFS interview and scope this out for now."
- 2026-12-17: "We don't have to be too stringent on the mechanisms", because Houston may bring new approval systems.
- From the Houston interview, 2026-12-17: ask in plain text with options A, B, C. Never use the question tool, because he reads on his phone.
- 2026-12-17: the conversation rules are for the skill, not for this interview. "You keep doing you."

## Stack (top first)

- passwords: "we probably need a password manager, honestly. It's got to move off of Google. Currently all my passwords live in Chrome."
  - Tony, 2026-12-17: "recently deneb went down becuase the payment method expired. helper needs to be able to help with this as much as possible".
  - Tony, 2026-12-17: "new codex signins needed as well across nodes and openrouter API". Each node needs its own Codex sign-in, because a copied one can log another out (`docs/cxh/PLAN.md` on feat/cxh). It prints a link and a code, like Claude's.
  - Checked 2026-12-17: Codex on mizar is installed and not signed in. alcor has no Codex sign-in file. altair has Codex 0.162.1, and its sign-in state did not print. An earlier request said altair's account is on the free plan. capella, lyra and shogun were not checked.
  - OpenRouter is used by the `dsh` plugin. Whether OpenRouter can issue a limited key per node was not checked.
  - Use cases for `credentials` so far: Claude and Codex renewals on every node, OpenRouter keys, DeviantArt, the Tencent billing page.
  - The record (journal aa10d239) says the Tencent payment hold had cleared before the outage of 2026-12-16, and that nginx lost port 443 to Tailscale during an upgrade. The repo fix for that had not landed when the journal was posted.
- sign-ins: "Please, do this sign in for me with that agent"
- purchases: "can you help me buy peanuts on Amazon? ... bring it all the way up, and then I just do one approval and it goes through." and "buying stays off. That's reasonable."
- accounts: "I want this to be plugged in to everything that I can plug into." He named UBC mail, Google Calendar, Slack and Wealthsimple. Text messages: his phone is unknown.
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

None is running.

## Closed

- gate, action-window, peers
