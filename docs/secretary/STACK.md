# Secretary: interview stack

## Purpose & Contents

This file holds the open state of the depth-first interview for Tony's personal helper agent. Closed decisions go to `docs/secretary/DECISIONS.md`.

## Goal

Tony, 2026-12-17: "I want like a special persistent agent for me that could act on my behalf if I asked it to." and "bring everything up to the final decision so that I can send and do stuff with a click."

## Current

Steps 1 and 2 are live, 2026-12-23. The secretary is seat `secretary/main` on mizar, reached from Houston. Tony tests it through live use. Steps 3 to 5 of `order` wait for their own plans, as does a Send with approval.

## Waiting on the user

- authenticator trial: step 1 passed on 2026-12-23. Latchkey is on his phone (SM-S942W, Android 17), installed by USB through capella. He said "looks good". Step 2 is set up (cloud dev 7216193, authenticator feat/opus b0515cc3). Tony paired at 16:04 on 2026-12-23. `status` was refused (403) after the pairing, and the deploy subagent is finding why. Tony, 2026-12-23: "set without fingerprint, unlock with fingerprint for the awm lock on latchkey". A subagent added that pause (versionCode 2). Its full run was stopped on Tony's word. Next: install versionCode 2 on his phone through capella (adb.exe at C:\Users\phybe\latchkey\platform-tools, needs the phone on USB). Then start a subagent that rebuilds the acceptance tests to finish in under 10 minutes, with the clock moved and not waited on, a set-up phone restored from a snapshot, and parallel emulators if needed, while the driver still acts only through the real app. Then test open, confirm, never and the pause on the real phone, which needs a caller standing in for the browser: the relay on deneb at latchkey (direct) and latchkey-cf (through Cloudflare) under his domain, his choice A on 2026-12-23, through the deneb_station role in scope `cloud/latchkey-relay`. Also the plugin on alcor under its own account, and latchkey-sync on capella. He pairs once it is ready.
- Tony renews mizar's Claude sign-in by hand between 2026-12-19 and 2026-12-22, because `credentials` will not exist by then. He was told on 2026-12-17.

## Preferences

- 2026-12-23: tests of the authenticator must run in under 10 minutes, even in serial. "I don't think it should take more than 10 minutes, even if tests are run in serial." Test expiry by moving the clock, not by waiting. "I think the tests are very poorly implemented. Maybe it's worth putting an agent on making that much better." Do not hold an install for a full run: "let's just proceed and move forward."
- 2026-12-20: use subagents only, no top-level sessions. "please only use subagent(s) from now on"
- 2026-12-18: leave details of how the secretary works day to day for Tony and the secretary to settle once it runs. On the reader's details: "this is a conversation between me and teh secretary". The same held for the summary times.
- 2026-12-18: leave an out-of-scope detail out entirely. "out of scope. out of mind. other wise it becomes, "oh, here is a detail but please ignore it""
- 2026-12-17: depth-first interview. "Let's just DFS interview and scope this out for now."
- 2026-12-17: "We don't have to be too stringent on the mechanisms", because Houston may bring new approval systems.
- From the Houston interview, 2026-12-17: ask in plain text with options A, B, C. Never use the question tool, because he reads on his phone.
- 2026-12-17: the conversation rules are for the skill, not for this interview. "You keep doing you."

## Stack (top first)

Empty.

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

Both builders finished on 2026-12-19 and were retired on 2026-12-20 at Tony's request. The combined journal is 11424a46-83b2-46cb-934d-8d750d718a89 in `authenticator/feat-acceptance`. Tony picked Opus's build on 2026-12-20: "prolly have to go with opus' / astra's is prolly not useable". A subagent of this session made two rounds of fixes (0cf9915f, c0eee6ce). A second review found no defect in the app. The third round fixed the plugin's installer and the cut-off after a failed save (b2afb6fd). The app is unchanged since c0eee6ce, which passed 43 of 43. The acceptance tests for the reminder and the cut-off are merged (58e557f7). This session then runs the full suite of 43, has the changes reviewed, and plans the trial on his phone with made-up accounts. The start commit is e892af2a of project `authenticator`. Its backup remote is `github`, private.

- `authenticator/opus` at 5b891d15, session cce7dcf8d766534e51b02064860d892183. The real 2FAS app, cut down. Build 1 in the reviews.
- `authenticator/astra` at f8bec842, session cx01a28cca0b3b7902a60600abb1181f11. A new app around upstream's `core/otp`. Build 2 in the reviews.
- This session rebuilt both commits and ran all tests again on altair: 42 of 42 each, in 77 and 22 minutes. Both blind reviews (`reviews/`) prefer Opus's build. Neither reviewer trusts either build with real codes yet.
- Fixes for Opus's build, checked in its code by this session: the reminder makes the plugin drop every later answer until it reconnects (`service.py` `on_frame`, `pairing.py` `mark_reminded`), the inherited export can write all keys without a password, an answered code can still be collected after a cut-off, and `adb` is not limited to USB.
- Fixes from the reviews, not checked: the unlocked app stays open for 30 s after leaving it, the pairing prompt does not name the relay, setup does not ask for the battery exemption, and the plugin needs an account of its own.
- License: 107 upstream files carry BUSL-1.1 headers, the first from August 2026, while LICENSE and README say GPL-3.0. 105 of them are in Opus's build, the Keystore code included. Upstream has no BUSL text in the repository.
- 2026-12-23: the pause (31af1a39 on feat/opus) is installed on Tony's phone as versionCode 2 (sha 238605b1…b6c). The pairing held. Only the pause tests and the touched tests ran on it.
- Latchkey tests: 4b922381 on feat/opus cuts the suite to 19 tests. Two cold runs on altair took 640 s (19 passed) and 630 s (18 passed). The miss in the second run was `test_r12_r14_r15_nothing_leaks`: the test secret turned up in a collected log, once in 15 runs. Rerun it with the logs kept to find whether the app or the testbed's logcat capture wrote it. Under 600 s twice in a row is not reached on a loaded altair. The next cuts are the reboot test r11 (98 s) and the RFC logins in r1, and both change what those tests cover. The other builder's driver lacks the new `save` and `load` commands. The app is unchanged since 31af1a39.
- The signing keys of Opus's build are copied to mizar, `~/.local/share/latchkey-signing/` (0700), and still on altair.

## Closed

- conversation, 2026-12-23: deferred to another session.
- houston-seats, 2026-12-23: channel's seat engine, a Seats view in Houston.
- order, 2026-12-23: five build steps, this session builds 1 and 2.
- name, 2026-12-23: later, with the secretary.

- gate, action-window, peers, passwords, handles, authenticator, sign-ins, purchases, accounts, watching, memory, sight, distance
