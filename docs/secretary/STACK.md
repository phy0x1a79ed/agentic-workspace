# Secretary: interview stack

## Purpose & Contents

This file holds the open state of the depth-first interview for Tony's personal helper agent. Closed decisions go to `docs/secretary/DECISIONS.md`.

## Goal

Tony, 2026-12-17: "I want like a special persistent agent for me that could act on my behalf if I asked it to." and "bring everything up to the final decision so that I can send and do stuff with a click."

## Current

authenticator/usb

## Waiting on the user

- Tony renews mizar's Claude sign-in by hand between 2026-12-19 and 2026-12-22, because `credentials` will not exist by then. He was told on 2026-12-17.

## Preferences

- 2026-12-17: depth-first interview. "Let's just DFS interview and scope this out for now."
- 2026-12-17: "We don't have to be too stringent on the mechanisms", because Houston may bring new approval systems.
- From the Houston interview, 2026-12-17: ask in plain text with options A, B, C. Never use the question tool, because he reads on his phone.
- 2026-12-17: the conversation rules are for the skill, not for this interview. "You keep doing you."

## Stack (top first)

- sign-ins: "Please, do this sign in for me with that agent"
  - authenticator: "possible to have our own authenticator app that also allows a tunnel for AWM?" On the build: "A, but full authenticator with the USB sync and port to AWM for secretary automation", then "so we need to scope that out first". No build starts before this topic closes and Tony sees the brief.
    - usb: "once per month USB connect verify and refresh". Open: which machine the phone plugs into, and what each connection does.
    - approve: proposed one tap per code. Not confirmed in words.
    - port: how AWM asks for a code and who may ask. Proposed: an awm plugin takes the place of the 2FAS server and extension, and a code is a handle that only the browser opens.
    - recovery: "some recovery path in case I change/lose phones". Proposed: revoke the old phone from Houston, restore an encrypted backup with a recovery key on paper, and print the main accounts' own recovery codes. The backup stays off alcor, and its key differs from the vault's.
    - race: "I just got codex and want to try a parallel build with opus med and astra med". Proposed: one brief, one start commit, a scope each, tests written beforehand. Models: opus medium on Claude Code and gpt-6.3-astra medium on Codex.
    - Facts, read from source on 2026-12-18, nothing built: the 2FAS Android app (GPL-3.0, commit 4ad83b2b, about 44,000 lines) has the tap-to-approve flow. Its server address sits in one place, `NetworkModule.kt:42`. It gets requests by Google push, so a fork needs its own Firebase project or another way to wake. Its server sees the site names, and hands out the browser's key at pairing. Its signing files are encrypted, so a fork signs with its own key. Aegis has no internet permission.
    - Facts: Tony's phone is `tonys-s26` on Tailscale, Android. altair has 16 cores, KVM and Docker but no Android tools. mizar has 4 cores and no KVM. Texted codes belong to `accounts`.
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

- gate, action-window, peers, passwords, handles
