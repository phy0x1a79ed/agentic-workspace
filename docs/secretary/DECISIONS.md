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

## passwords, 2026-12-17

**Question.** Where do Tony's passwords live, and what may the helper use?

**Tony's words.** "Are there open source alternatives? We can host this by ourselves on Alcor." "vaultwarden, sure". "can this be a plugin? credentials?" "credentials needs access levels". "we need to somehow allow google account, but banks stay off limits". "helper gets more access to credentials."

**Design.**
- Vaultwarden runs on alcor and answers only on Tailscale. Tony uses the normal Bitwarden apps and moves his passwords out of Chrome. It updates by itself, because recent releases fix security holes. An encrypted copy goes to another machine each night. Tony keeps the master password on paper.
- A new awm plugin, `credentials`, runs on alcor in front of it. It fills a login into alcor's browser, renews sign-ins that expire, and lists what exists and when it ends. It returns no password to any agent. It checks that the page belongs to the login's site before it fills.
- Only the helper can fill and renew. `auth` stays separate: it controls who gets into awm.
- Each login has a level, and the plugin enforces it:
  - **open**: the helper uses it when Tony asks. This is the default.
  - **confirm**: each use waits for Tony's OK in Events. His main Google account is here.
  - **never**: the plugin has no copy. His banks and Wealthsimple are here. Tony signs in himself, and the helper reads what stays signed in.
- The first uses are a Claude Code sign-in, which tests the renewal with no password, and DeviantArt, which tests a stored password. This replaces the Houston interview's choice to build nothing for Claude renewals.

**Open.** Whether the plugin fills a payment card. See `STACK.md`.
