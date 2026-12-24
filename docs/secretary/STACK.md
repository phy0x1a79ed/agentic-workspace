# Secretary: interview stack

## Purpose & Contents

This file holds the open state of the depth-first interview for Tony's personal helper agent. Closed decisions go to `docs/secretary/DECISIONS.md`.

## Goal

Tony, 2026-12-17: "I want like a special persistent agent for me that could act on my behalf if I asked it to." and "bring everything up to the final decision so that I can send and do stuff with a click."

## Current

order / houston-seats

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

- order: how it ships beside the Houston build.
  - Tony, 2026-12-23: "houston needs to support seats / the secretary is implemented as a seat". A seat today is social's persistent agent bound to one chat (`core/plugins/social/src/seats/`): a message starts or resumes its agent, it stops after 4 h idle and resumes with its conversation. His two Discord DMs are trusted seats (altair and mizar). Houston has no seats yet.
    - He chose A on 2026-12-23 (one seat from Houston and Discord), then withdrew Discord the same day: "I think we may not need connections to discord. this is a web app. calls is prolly the only reason to have this, but through discord may be awkward due toi the multiple hops of STT, TTS, etc". The secretary is a Houston seat only. No new Discord bot.
    - Build order, Tony "ok" on 2026-12-23: (1) the seat on mizar under its own account, reads and drafts, each send on his approval; (2) seats in Houston; (3) alcor locked down: agents lose logins, the gateway account loses passwordless sudo, maintenance by passkey approval; (4) the browser on its own account with a pinned key, then real sign-ins; (5) purchases last, each on his OK.
    - houston-seats: Tony, 2026-12-23: "we could do the design now and then hand everything to an implementation agent". He chose B, the design here, built on the finished Houston redesign (awm/houston-gui). Then one formal plan for steps 1 and 2, handed to an implementation agent. A survey subagent read the redesign (awm/houston-gui):
      - Houston already lists seat sessions as ordinary sessions, and a message from Houston reaches the agent through the harness's send, or resume when stopped. Houston has no named or pinned session.
      - Gaps: a reply to a Houston message never reaches Discord (Discord gets only social `send`); Houston's resume bypasses the seat, so a seat stopped for idleness and resumed from Houston likely gets a second agent at the next Discord message (`core/plugins/channel/src/seat/engine.rs` reclaim); Retire must mean stop for a seat; a stopped secretary drops off the Sessions wheel; an exhibit answered in Discord must be withdrawn in Houston.
      - Tony, 2026-12-23, on the mock (https://claude.ai/artifact/NeHAfwzAVUzaByfCXRpGEp): "a drop-down arrow for the sessions tab that would let it switch to seats versus sessions. Maybe the secretary can get its own button there." Then: "I'm not sure how that translates to mobile though." A mock subagent adds the drop-down, a Seats list and a Secretary button.
      - The two-front gaps (replies to Discord, resume through social's seat) fall away with Discord. A Houston seat can build on cch's pinned jobs (`revive_pinned`).
      - Seats list, Tony 2026-12-23: "fold in the socials seats. we should only have 1 mechanism for persistent agents...". Seats lists every lasting agent, social's chat seats and the secretary. One mechanism runs them all. The survey found:
        - Channel's seat engine (`core/plugins/channel/src/seat/`, runs in each seat host's channel service, mizar for Discord) is the one real mechanism: durable queue, wake on message, idle stop, resume with the conversation, registry. Room seats need no social. Social's seats only route chat lines to a host. Its `social_keepers` tables are dead.
        - cch and cxh pin every job (Houston's starts and vault orders too) and `revive_pinned` revives them all after a reboot, seat agents included, so two layers decide whether a seat agent lives. Houston's resume-on-message (`houston/src/http.rs:379`) duplicates the engine's wake.
        - Proposed shape: Houston lists seats from channel and posts a typed message into the seat's room; the engine alone revives seat agents; a lasting agent is a seat, and pinned means only spared from idle retirement. Revival of ordinary sessions after a reboot is out of this topic. Tony, 2026-12-23: "houston is not responsible for this". On the plugin: "we shold just use that rather than have houston creatre its own".
      - Houston change to fold into the plan, Tony 2026-12-23: "agents now attempt to give the claude.ai url link, but should switch to the houston link isntead". He means the session link (A): an agent gives Houston's page for a session instead of https://claude.ai/code/session_….
      - Houston fix to fold into the plan, Tony 2026-12-23: "the link for a machine in the netowrk page should go to the awm landing page for that node, not the tailscale machine page".
      - Houston fix to fold into the plan, Tony 2026-12-23: "empty circles in session should stay empty". His screenshot (~/Downloads/houston/image (30).png) shows a hollow session circle on the Sessions wheel with a branch line drawn into it, up to its centre. Lines must stop at the circle's edge.
  - Found on 2026-12-21: an agent in the gateway's account can ask the authenticator for codes in the browser plugin's name, with `keys/plugins/browser.key` or with `keys/node.key`. Real logins stay at confirm or never until awm closes both. That takes two changes: the browser plugin gets an account of its own, and the SDK admits callers of `authenticator-codes` only against a pinned browser key. The same hole applies to the `secrets` plugin's design.
  - Found on 2026-12-23: the gateway's account on alcor has passwordless sudo, so any agent there can read the plugin's `pairing.json`, whatever account the plugin runs under. Closing this is Tony's call.
  - alcor-service-box: Tony, 2026-12-23: "lets make alcor a service only box and prevent agents from running there." No agent works on alcor now. Agents on mizar, capella, lyra and rtmac log in there as tony, with passwordless sudo, and awm's rollout uses the same path. He chose C on 2026-12-23: agents lose their logins on alcor, and one locked-down account can only install awm releases.
    - Tony, 2026-12-23, on maintenance: "this is hard... we need someway to be able to do maintenance....". He chose A: an agent asks to get in, with a reason. He approves with one passkey tap. That session then gets a login with sudo for a set time, with every command logged, and the door shuts by itself. He keeps his own key and sudo password for when awm is down. This needs Houston's approvals, so it is built in `order`.
- conversation: "some mechanism which probably involves like a skill among other infrastructure to allow conversations", with "no long essays", "knowing when to talk, knowing when I've finished saying what I needed to say, taking turns". Other agents reuse it. He uses it "mostly from like when I'm driving", and this agent pilots it.
  - Houston's voice decision covers speech to text that Tony checks before he sends it. It has no speech out and no hands-free turn taking.
  - Tony, 2026-12-17: "Let's do the conversation skill at the end."
  - Proposed: two parts. A manners skill that any agent can load, and turn timing built into what carries the voice.
  - Tony, 2026-12-17: "I think I want voice to work through Discord." Withdrawn 2026-12-23: calls through Discord "may be awkward due toi the multiple hops of STT, TTS, etc". Calls are the one reason he named for Discord.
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

Both builders finished on 2026-12-19 and were retired on 2026-12-20 at Tony's request. The combined journal is 11424a46-83b2-46cb-934d-8d750d718a89 in `authenticator/feat-acceptance`. Tony picked Opus's build on 2026-12-20: "prolly have to go with opus' / astra's is prolly not useable". A subagent of this session made two rounds of fixes (0cf9915f, c0eee6ce). A second review found no defect in the app. The third round fixed the plugin's installer and the cut-off after a failed save (b2afb6fd). The app is unchanged since c0eee6ce, which passed 43 of 43. The acceptance tests for the reminder and the cut-off are merged (58e557f7). This session then runs the full suite of 43, has the changes reviewed, and plans the trial on his phone with made-up accounts. The start commit is e892af2a of project `authenticator`. The project has no backup remote.

- `authenticator/opus` at 5b891d15, session cce7dcf8d766534e51b02064860d892183. The real 2FAS app, cut down. Build 1 in the reviews.
- `authenticator/astra` at f8bec842, session cx01a28cca0b3b7902a60600abb1181f11. A new app around upstream's `core/otp`. Build 2 in the reviews.
- This session rebuilt both commits and ran all tests again on altair: 42 of 42 each, in 77 and 22 minutes. Both blind reviews (`reviews/`) prefer Opus's build. Neither reviewer trusts either build with real codes yet.
- Fixes for Opus's build, checked in its code by this session: the reminder makes the plugin drop every later answer until it reconnects (`service.py` `on_frame`, `pairing.py` `mark_reminded`), the inherited export can write all keys without a password, an answered code can still be collected after a cut-off, and `adb` is not limited to USB.
- Fixes from the reviews, not checked: the unlocked app stays open for 30 s after leaving it, the pairing prompt does not name the relay, setup does not ask for the battery exemption, and the plugin needs an account of its own.
- License: 107 upstream files carry BUSL-1.1 headers, the first from August 2026, while LICENSE and README say GPL-3.0. 105 of them are in Opus's build, the Keystore code included. Upstream has no BUSL text in the repository.
- 2026-12-23: the pause (31af1a39 on feat/opus, unpushed) is installed on Tony's phone as versionCode 2 (sha 238605b1…b6c). The pairing held. Only the pause tests and the touched tests ran on it.
- Running: a subagent rebuilds the acceptance tests to run in under 10 minutes serial, by moving the clock and starting from snapshots. It commits on feat/opus and reports once.
- The signing keys of Opus's build are copied to mizar, `~/.local/share/latchkey-signing/` (0700), and still on altair.

## Closed

- name, 2026-12-23: later, with the secretary.

- gate, action-window, peers, passwords, handles, authenticator, sign-ins, purchases, accounts, watching, memory, sight, distance
