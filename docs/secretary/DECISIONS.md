# Secretary: decisions

## Purpose & Contents

This file holds one section per closed topic of the helper agent interview, in the order they closed. Open topics are in `docs/secretary/STACK.md`.

## gate, 2026-12-17

**Question.** What needs Tony's OK, and what can the helper do as soon as he asks?

**Tony's words.** "Let's go with B. The only things that reach other people cost money or can't be undone. Probably need like a hook to block specific events."

**Design.**
- An action that reaches other people, costs money or cannot be undone needs his OK each time. Examples are messages, emails, reactions, calendar invites, orders and permanent deletes.
- The helper does everything else when he asks, such as adding to his own calendar, saving a draft or signing in to a site.
- The helper proposes an action as an entry in Houston's Events module. Houston carries it out when Tony presses OK. The helper has no send verb.
- A hook blocks the gated actions on every other route and tells the helper to propose an action instead. A hook sees a browser click as an element number, so the check for buttons such as Send and Place order belongs in the browser plugin, which knows the label.

**Not tested.** The hook and the browser check.

## action-window, 2026-12-17

**Question.** What does Tony see when the helper wants to send something, and who may use it?

**Tony's words.** "for the events page, all the agents can use it, but the helper is special and has like special piping that can, you know, push a message draft with a send button that gets piped to the actual channel. Normal agents shouldn't have access to that." On the undo wait: "B makes sense. You can even get like a bar that slides across the bottom to indicate when it happens." "other sessions don't have this, don't even know it exists."

**Design.**
- Houston's Events module is the framework. The helper adds one kind of entry, an action, with a Send button that goes to the real channel.
- Only the helper can create an action. The tool that creates one is not listed, described or callable in any other session. Other agents keep questions, plans and products.
- An action shows the channel, the account, the recipient, the content and the attachments. It appears in Events and in the helper's chat.
- Tony edits the content in place, adds files, or tells the helper what to change, and the same draft updates. Houston sends exactly what the screen shows.
- A reaction shows the original message and the emoji. An order shows the items and the total. A delete shows what goes.
- Send waits about 10 seconds with an Undo button and a bar that slides across the bottom. An order skips the wait.
- Reject sends nothing. Tony can tell the helper why.
- Houston's passkey lock covers Send, as it covers every action there.

**Where it lands.** Houston does not exist yet. Its session, cxh/unified-chat, needs to know that Events takes an entry kind that one agent alone can create.

## peers, 2026-12-17

**Question.** How do the helper and the worker sessions reach each other, and who may stop the helper?

**Tony's words.** "Communication across agents, so like from the helper to actual worker sessions, and then from worker sessions to the helper, should be possible. But I think this is more like speak when spoken to." "The helper wouldn't need like constant updates back though. The helper can just go and check if it wants to." "I guess retire should be possible. Maybe just like guarded somehow. Maybe none of this actually matters".

**Design.**
- The helper is an ordinary peer that workers can see and message. This replaces the earlier plan to hide it. Its power to create an action stays unknown to other sessions, as action-window says.
- The helper messages a worker at key points: to start it, to correct it, and to tell it that a sign-in is done.
- A worker answers when the helper asks it something, and sends no progress updates. The helper reads the worker's state and journals when it wants to know.
- A worker that needs Tony posts to Events, as before.
- The helper runs as a seat. Its memory is on disk, so a new session can take over.
- A worker's request to stop or interrupt the helper needs Tony's OK. Tony can restart it from Houston.

**Evidence, read from source.** A seat has no stop guard today. Any trusted session may stop any session (`core/plugins/reflection/src/trust.rs`), and `stop_other` refuses only a job that `start_other` did not create. After such a stop, the seat starts a new agent on its next message and does not resume the old conversation (`core/plugins/channel/src/seat/engine.rs`).

## passwords, 2026-12-18

**Question.** Where do Tony's passwords, keys and cards live, and what may the helper use?

**Tony's words.** "We can host this by ourselves on Alcor." "vaultwarden, sure". "credentials needs access levels". "we need to somehow allow google account, but banks stay off limits". "helper gets more access to credentials." "payment card works". "API design works -> but prolly should fold into teh same secrets plugin for passwords, etc."

**Design.**
- Vaultwarden runs on alcor and answers only on Tailscale. Tony uses the normal Bitwarden apps and moves his passwords out of Chrome. It updates by itself. An encrypted copy goes to another machine each night. Tony keeps the master password on paper.
- One new awm plugin, `secrets`, runs on alcor in front of Vaultwarden. It holds passwords, API keys and one payment card. No other secret store is built.
- `secrets` never returns a secret to an agent. It acts with the secret instead:
  - It fills a login into alcor's browser, after it checks that the page belongs to the login's site.
  - It fills the card into a payment page. Each use shows Tony the site and the amount in Events, and waits for his OK. A low-limit or virtual card is preferred.
  - It gives an API key only to the program that needs it, on the node that needs it. Each node gets its own OpenRouter key with a spending limit.
  - It renews sign-ins that expire, such as Claude and Codex on each node. Each node signs in itself, because a copied sign-in can log another node out.
  - It lists what it holds and when each item ends, never the secret.
- Only the helper can fill and renew. `auth` stays separate: it controls who gets into awm.
- Each item has a level, and the plugin enforces it:
  - **open**: the helper uses it when Tony asks. This is the default.
  - **confirm**: each use waits for Tony's OK in Events. His main Google account and the card are here.
  - **never**: the plugin has no copy. His banks and Wealthsimple are here.
- For an expired payment method, the helper tracks what each card pays for and when it expires, warns a month ahead, spots a failed-payment email, and takes the billing page up to Tony's OK.
- First uses: a Claude Code renewal, a Codex renewal, the OpenRouter keys, DeviantArt and the Tencent billing page. This replaces the Houston interview's choice to build nothing for Claude renewals.
- Today each plugin's manifest names its secrets, and the gateway passes them from the node's secrets file as variables at start. Whether `secrets` takes over that file is left to the build.

**Where it landed.** Design only. The general pattern of passing a pointer instead of the thing is the topic `handles` in `STACK.md`.

## handles, 2026-12-18

**Question.** How do agents pass a pointer to a thing instead of the thing, and how does a secret reach a page that no agent may see?

**Tony's words.** "agents in general may want to pass around pointers to things rather than the thing themselves (images, large bodies of text, files, etc)". "We have to design here because even though every agent uses it, I guess we will use it first." On live or fixed: "A". "we want an actual handles plugin to maange this behaviour".

**Design.**
- A handle is plain text: the plugin that holds the thing, then that plugin's own name for it. Examples are `files:mizar:/path`, `secrets:deviantart`, `social:gmail/<message id>` and `journal:<post id>`.
- A handle always points at the live thing. No copy is made. A send that Tony approved goes out with the thing as it is at send time. This matches Houston's shown files (harness-chat `cases/images-and-files`).
- A new `handles` plugin opens a handle. It passes the open to the owner plugin, with the original caller. The owner decides whether that caller may open it. No central list of handles exists.
- Nothing intercepts a call. A tool that only passes a handle along, such as reflection when it starts a worker, treats it as text. Only a tool that uses the contents opens it: the browser to fill, social to attach, Houston to show.
- A secret never reaches an agent. The browser asks `secrets` for it through `handles`, `secrets` checks the item's level (a confirm item waits for Tony's OK in Events), and the browser types it into the page and returns nothing. The browser and `secrets` both run on alcor, so the secret stays on alcor. `pick_login` already works this way for Chrome's saved passwords.
- Filling belongs to the browser. `secrets` only holds secrets and decides who gets them.

**Where it landed.** Design only. The helper is its first user. Every agent may use it later.

## authenticator, 2026-12-18

**Question.** How does the secretary get past a sign-in code, and how does Tony keep control of his codes?

**Tony's words.** "possible to have our own authenticator app that also allows a tunnel for AWM?" "once per month USB connect verify and refresh". "some recovery path in case I change/lose phones". "full authenticator with the USB sync and port to AWM for secretary automation". "How can we get something liek googles push service but we host it ourselves on something like deneb?"

**Design.**
- Fork the 2FAS Android app. It already has code storage and a flow that approves a request from another machine. Writing one from scratch would repeat the parts where a bug locks Tony out.
- The setup keys stay on the phone, apart from the passwords in the vault.
- Each login has a level, set only on the phone. An open login's code goes out with no tap. A confirm login needs a fingerprint. Banks and Wealthsimple are never. The cost of automatic codes is that whoever takes over alcor can also get the codes of open logins. A limit and a notice on each code reduce it.
- Only the secretary can ask, and the code goes straight to the browser.
- The phone holds its own connection to a relay on deneb. Tony hosts the push himself, so Google push is out. Tailscale is out as the path, because Android runs one VPN at a time. Google push returns only if Samsung keeps closing the connection.
- The phone plugs into capella or lyra once a month. The sync renews the pairing, saves and checks a backup, and updates the app. The backup goes to the PC and mizar, never alcor.
- Recovery needs the backup and a recovery key on paper.
- Opus and Astra, both at medium effort, build the whole thing from one brief. Tests decide first, then a blind review by both models, then Tony.

**Where it landed.** The brief is `briefs/authenticator.md`. Tony approved it on 2026-12-18. The project is `authenticator`.

## sign-ins, 2026-12-18

**Question.** What does a sign-in need beyond `secrets` and the authenticator?

**Design.** Nothing more. `secrets` fills the password, the authenticator gives the code, and a step that only Tony can do, such as a passkey, waits for him in Events.

## purchases, 2026-12-18

**Question.** How does the secretary buy something, and what does it do when the request is loose?

**Tony's words.** "bring it all the way up, and then I just do one approval and it goes through." "If I give a request and it's clear, I mean, you basically just do it. But if you're unsure, you ask more questions. The same thing should happen here. And then the default is you like to give options, so we can just keep that."

**Design.**
- The secretary fills the cart in alcor's browser and stops at the last page. Events shows the items, shop, total, address, delivery date, card and product link. Only Tony's OK places the order.
- When the total, an item or the address changed after he saw it, the order stops and he is asked again.
- A subscription or a free trial counts as a purchase. Its entry names the renewal date and price.
- A clear request goes straight to a filled cart. When the secretary is unsure, it asks first and gives options. This is judgement, as in any conversation with him, and not a rule for shopping alone.

**Where it landed.** Design only. The asking rule also belongs to the `conversation` topic.

## accounts, 2026-12-18

**Question.** How does the secretary reach each of Tony's accounts?

**Tony's words.** "I want this to be plugged in to everything that I can plug into." On texts: "it should be able to search at least. send can be off the table." On UBC mail in the browser or forwarded to Gmail: "A C is already done, but Id liek for a proper conenction as well".

**Design.**
- **Texts**: Google Messages in alcor's browser, paired once. awm copies new messages into a private, searchable store on alcor. The tool has no send function.
- **UBC mail**: Outlook in alcor's browser, for search, replies and sending after Tony's OK. The mail that already forwards to his Gmail gives quick notice of new mail. A reply always goes out from the UBC address.
- **Google Calendar**: Tony approves the Calendar scope once. The secretary reads freely and changes his own events when he asks. An event that notifies other people waits for his OK in Events.
- **Gmail, Slack, Teams, Discord**: as awm reads them today. Sending goes through the action window.
- **Wealthsimple**: look only, in alcor's browser. Tony signs in himself, because `secrets` holds no copy.

**Where it landed.** Design only. Not tested: Google Messages and Outlook in alcor's browser, and how long a Wealthsimple sign-in lasts there.

## watching, 2026-12-18

**Question.** What does the secretary tell Tony without being asked, and when?

**Tony's words.** "help me keep track of key events and help me schedule". On Wealthsimple: "I kind of don't want to watch stocks every day because it's bad for my heart." On a morning and an evening summary: "B -> breif for today; summary/review of what happened".

**Design.**
- **Right away**: something goes wrong if he does not see it within a few hours, such as a meeting moved to today, a failed payment, a security alert, or a person who waits on him with a deadline. It goes to his phone.
- **Morning brief**: today's calendar, who waits on a reply, and deadlines that come up.
- **Evening review**: what happened today, what the secretary did, and what is still open.
- **Only when asked**: everything else.
- Wealthsimple never shows prices or daily moves. It speaks up about a failed deposit, a transfer or sign-in he may not have made, a tax form or a deadline.
- "Don't tell me about these" and "always tell me about this" hold from then on.

**Where it landed.** Design only. Both summaries are Events entries in Houston. The times are not set.

## memory, 2026-12-18

**Question.** What does the secretary keep between conversations, and who can find it?

**Tony's words.** On notes it writes by itself, listed in the evening review: "A". "can we make this a private source reachable through search?" "it can basically just be a segment of the current journal system?" "sure, we can add access levels to reveal approvals".

**Design.**
- The notebook is a private segment of the journal, as a private project of the secretary. It holds people, preferences, promises in both directions, and his corrections.
- The secretary writes notes by itself. The evening review lists the notes of that day, and Tony removes one with a tap.
- A note is short and holds a handle to the original. It never copies a message, password, code or card number.
- The secretary searches its notebook freely. Another session sees nothing until Tony approves its request.
- The journal gains two things:
  - **Access levels on reveal approvals.** Today one approval opens every private journal to the session for 8 hours. Each private segment gets its own level and approval, and a request names the segment it wants.
  - **Real deletion.** An edit keeps every earlier version, and no delete verb exists. A removed note leaves the history and the copies too.
- Private posts are hidden from search today but not locked on disk (`FEDERATION.md` § *Private search*). The topic `distance` covers the lock.
- The copied texts stay in their own store on alcor. Search treats them as another private source with its own approval.

**Where it landed.** Design only. The two journal changes serve every private project.

## sight, 2026-12-18

**Question.** What may the secretary see, and what may get back out?

**Tony's words.** "Absolutely everything." On leaving private details out of a message to someone else and telling him: "A by default, but it should really ask if unsure".

**Design.**
- The secretary reads every channel, project and private segment without asking each time.
- Its own conversations are private, with their own access level. Another session needs Tony's approval to read them.
- It answers another agent with only what the task needs. It asks Tony first when the answer reveals something private.
- A worker it starts gets only what the job needs, by handle where possible. A handle opens nothing that the worker could not already open.
- Its public journal entries say what was done and leave out private details.
- In a message to another person, it leaves the private part out and tells Tony so beside the draft. When it is unsure, it asks before it drafts.

**Where it landed.** Design only.

## distance, 2026-12-18

**Question.** How is the secretary's power kept apart from the outside text it reads?

**Tony's words.** "there will maybe be like multiple models running this, just so there can be some distance between things like email and all the power." On the details: "this is not something we need to work out now this is a conversation between me and teh secretary".

**Design.**
- The direction: a reader model with no tools opens outside text and passes a form and a handle to the secretary. Outside words are marked as someone else's, never as an instruction. Tony's OK stays on everything that matters.
- The secretary runs under its own system account on mizar, so ordinary agents cannot open its notebook or conversations.
- Tony works out the rest with the secretary once it runs: what the form holds, and when the secretary may read an original.

**Where it landed.** Design only.

## name, 2026-12-23

**Question.** What is the secretary called?

**Tony's words.** "I want like a real person name." Given Iris, Milo, Wren, his own pick, or later, he chose "E": later.

**Design.** The secretary starts under a working name. Tony and the secretary pick its real person name together once it runs.

**Where it landed.** Design only.

## order, 2026-12-23

**Question.** How does the secretary ship beside Houston, and in what order?

**Tony's words.** "houston needs to support seats / the secretary is implemented as a seat". On Discord: "I think we may not need connections to discord. this is a web app." On alcor: "lets make alcor a service only box and prevent agents from running there." On maintenance: "this is hard... we need someway to be able to do maintenance....". On the order: "ok". On who builds: "are you comfortable implementing since you will write the plan anyways?"

**Design.**
- The secretary is a seat, reached in Houston only. It has no Discord bot. It still reads Discord like any channel.
- The build order:
  1. The secretary seat on mizar, under its own account. It reads and drafts. Each send waits for Tony's approval.
  2. Seats in Houston (see houston-seats).
  3. alcor becomes a service box. Agents lose their logins there. The gateway's account loses passwordless sudo. One locked-down account installs only awm releases. Maintenance: an agent asks with a reason, Tony approves with one passkey tap, the session gets a time-limited sudo login with every command logged, and the door shuts by itself. Tony keeps his own key and sudo password.
  4. The browser plugin gets its own account, and the SDK admits `authenticator-codes` callers only against a pinned browser key. The same fix covers `secrets`. Real sign-ins start after this. Until then real logins stay at confirm or never.
  5. Purchases last, each on Tony's OK.
- This session writes the plan for steps 1 and 2, builds it with subagents after Tony approves, and ships it.

**Where it landed.** Steps 1 and 2 are on awm `release` and live on every node, 2026-12-23 (merges a889b375, then the fixes on `feat/secretary-seats`). The plan changed step 1 in two ways. The secretary runs in Tony's account inside its private project `secretary/main`, and its own account comes with step 3. It reads and drafts only: no channel sends as Tony yet, so a Send with approval is its own later plan.

## houston-seats, 2026-12-23

**Question.** How does Houston support seats?

**Tony's words.** "a drop-down arrow for the sessions tab that would let it switch to seats versus sessions. Maybe the secretary can get its own button there." "fold in the socials seats. we should only have 1 mechanism for persistent agents..." "we shold just use that rather than have houston creatre its own". On reboot revival of ordinary sessions: "houston is not responsible for this".

**Design.**
- Channel's seat engine (`core/plugins/channel/src/seat/`) is the one mechanism for lasting agents. Houston keeps none of its own.
- Houston's Sessions tab gets a drop-down: Sessions or Seats. Seats lists every seat the engine keeps, social's chat seats and the secretary. The secretary has its own button. A sleeping seat stays listed.
- A message typed to a seat in Houston goes into the seat through channel. The engine wakes or resumes the agent. Retire puts a seat to sleep.
- The engine alone brings seat agents back after a reboot. Revival of other sessions is not Houston's concern.
- Folded in: hollow circles on the Sessions wheel stay empty; agents give Houston's session link instead of the claude.ai session link; a machine on the network page links to awm's page for that node; social's dead keeper tables go.
- The mock: https://claude.ai/artifact/NeHAfwzAVUzaByfCXRpGEp (version "seats view").

**Where it landed.** awm `release`, 2026-12-23, branch `feat/secretary-seats`. The seat `secretary/main` is declared on mizar with front `houston` and level trusted.
- A Houston seat has no room. Only the Houston plugin, with no session behind the call, may post to it. Tony's line reaches the agent untagged, as his own turn through the harness `send`, whether the agent is awake or the line wakes it. A line from another agent keeps its tag. A room seat's line comes from anyone holding its link, so a room must never feed a seat that treats its lines as Tony.
- A drafts-only hook (`core/hooks/secretary-gate-hook.py`) refuses the secretary's posts outside its seat and social's send verbs, and refuses its edits to that hook. The Bash match is best effort, and a session the secretary starts with `start_other` is not gated.
- kb shows every private journal to the session in the seat that `AWM_KB_STANDING_REVEAL` names. The gateway refuses a `[kb]` table in the install config, so the name rides in the config's `[env]`, set in the cloud inventory's `host_vars/mizar.yml`.
- Tony, 2026-12-23: "Secretary looks good, I will test through live use."

## conversation, 2026-12-23

**Question.** How does Tony converse with agents by voice, with turn taking and no long essays?

**Tony's words.** "defer conversation to another session". Calls through Discord "may be awkward due toi the multiple hops of STT, TTS, etc".

**Design.** Deferred to another session. The open state is in journal post f732f25f-268d-4913-a6ee-e03f970b18ed (tag `deferred`).

**Where it landed.** Not built.
