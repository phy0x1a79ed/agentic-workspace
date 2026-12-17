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
