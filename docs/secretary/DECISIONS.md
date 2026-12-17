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

## hidden, 2026-12-17

**Question.** Can other sessions see the helper?

**Tony's words.** "the secretary shouldn't be listed as like a peer session."

**Design.**
- The helper is in no session list that another agent can read. No agent can message it, and its journals and transcripts are in no agent's search. Tony sees it in Houston.
- A stuck session posts its request to Events, as it does for Tony. The helper reads Events. When a sign-in is done, the session gets the answer on its own entry, with no mention of the helper.
- Claude Code lists local sessions by itself, outside awm. So the helper needs its own system account or container on mizar. That also keeps its files and passwords from sessions that run as `tony`.

**Not tested.** That a separate account keeps it out of Claude Code's own list.
