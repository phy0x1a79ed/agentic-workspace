# Plan: Houston's session tree as rows that bend into a ring

## Purpose & Contents

This file is the build plan for the session tree's redesign. It holds the problems, the goals, the conditions for done and the tasks. The decisions behind it are in `DECISIONS.md` § tree/parents and in `STACK.md` § tree-rework. Delete this file when the redesign is live.

## Context

Tony can open any session from Houston's tree, but he cannot find one in it quickly. The redesign turns the ring into rows that he scrolls, draws the links he expects, and bends back into the full ring when he zooms out. He used a mock with his real sessions on 2026-12-18 and chose how it behaves.

## What you said

> Running sessions can be found in the tree, but it's still hard to find, so I think the tree needs to be reworked.

> I want to change so that the center is on the left instead. Then the scroll goes vertically, and then time is still radial outwards. However, we should make that more, well, less true time.

> sessions just get a single dot, and the dot is like current now.

> as I zoom out, becomes more curved and then eventually turns into the full ring tree. It lets me see like the phylogeny of all projects.

> the radial distance near the center, which is like the oldest, should be more compressed, and that should be like more summarized

> for the running sessions, I think a button that kind of like hides or quote unquote collapses the non-running sessions would be good. But the relationship tree should still show.

> a button that just quote unquote centers, as in places the currently active chat window or finds it in the tree

> we need to differentiate read vs search hit
> then cited > opened > started > same scope

## Issues

- I1. Running sessions are scattered around a ring, with no names beside them.
- I2. The tree ignores opened journals, so a session told to continue another shows no link to it until it writes its own journal.
- I3. awm records a listed journal and an opened journal as the same read.
- I4. The newest parent wins a tie, which often picks a passing lookup over the work a session continues.
- I5. Sessions with no project, such as misc and the secretary, appear as parents of unrelated work.
- I6. awm keeps no record of the projects that a session worked in before it moved.
- I7. Each session shows a start dot and an end dot, which reads as two sessions.

## High-level goals

- G1. Find any running session, or the open chat, at a glance.
- G2. See which work each session continues, as soon as it picks that work up.
- G3. Zoom out to see how all projects grew.
- G4. Keep hub sessions from distorting the tree.

## Acceptance criteria

- A1. At a phone width of 390 px, each running session shows one row with its name and one dot at the right edge.
- A2. "Running only" leaves the running sessions and faint lines for their ended ancestors.
- A3. "Find my chat" centres the open chat's row up and down.
- A4. One zoom gesture moves from rows to a closed ring. The order of sessions never changes on the way.
- A5. A session that opens one journal of another session gets a line to it by the end of that turn. A search hit or a list draws no line.
- A6. The main parent follows cited, opened, started, same scope. The first one opened wins a tie.
- A7. The Astra test session hangs under the session whose journal it opened, although it moved to another project afterwards.
- A8. misc is no session's main parent unless a journal cites it.
- A9. Lines to other parents show only for the selected session.
- A10. In the ring, names do not overlap, and the oldest sessions of a project fold into one count that opens on a tap.
- A11. A tap on a session opens its chat, as it does today.

## Tasks

- T1. Record an opened journal apart from a listed one (G2).
- T2. Build the links by the agreed rules (G2, G4).
- T3. Compact.
- T4. Replace the tree's layout and drawing with rows that bend into the ring (G1, G3).
- T5. Add the two buttons, the selection lines and the summary of old sessions (G1, G3).
- T6. Check the page on a phone and on a desktop with real sessions (G1, G3).
- T7. Simplify.
- T8. Draft the doc updates.
- T9. Compact.
- T10. Release to all machines and verify the links live (G2).
- T11. Debrief.

## Approach by task

### T1. Record an opened journal apart from a listed one

This changes the journal service's store and its `reads` verb. A fetch that names one post marks the read as opened and keeps the time of the first open. A document opened through `search` counts the same. A list or a search hit stays a plain read, which the debrief still uses to suggest citations. `reads` returns the mark, and it answers for many sessions in one call so that the tree does not make a hundred. Old rows hold no mark, so the migration marks a read as opened when no other journal was read at the same instant.

Removes: none. The plain read keeps its use at debrief.

Gotchas: the migration changes stored state on every machine, so test it on a copy of mizar's journal store. A rollback must still read the table. A journal hidden from a session must stay hidden in the new answer.

### T2. Build the links by the agreed rules

This changes the tree's server side in the `houston` plugin. The server sends each session's main parent, the kind of that link and the other parents. An open counts when the session worked in that journal's project, now or before. Houston notes each project that it sees a live session in, and keeps those notes across a restart. The projects of a session's own journals count too. A session with no project makes no main parent through an open or a start. The link refreshes when a live session changes state.

Removes: the rule that lets the newest parent win a tie, and the parent choice in the page.

Gotchas: take "no project" from where the session is, not from where it posted. misc posted under `cloud`. Drop a link whose parent started later than its child. An ended session has only its journals to place it.

### T3. Compact

Handoff: T1 and T2 are committed and tested on `feat/harness-chat`. The mock is `docs/harness-chat/mock/tree.html`. It needs a data object in place of its `DATA` marker. Re-read this file, then start T4.

### T4. Replace the tree's layout and drawing

This rewrites the tree module of the page. The mock holds the geometry to carry over: one bend value drives both the row height and the curve, and at full bend the rows close into a ring around one point. Time is squeezed, so the last hour, day, week and month each get the same width. A child starts at least one step to the right of its parent's start. A project groups the sessions that have no parent, and the groups with the latest activity come first.

Removes: the circular layout, its camera, its start dots and the fold by count.

Gotchas: a session that starts or ends must not move the row under the reader's finger. Pinch, scroll and tap share one surface on a phone. A squeezed axis moves as time passes, so redraw on an event or when the tree comes back into view.

### T5. Add the buttons, the selection lines and the summary

"Running only" and "Find my chat" sit in the tree's bar. Find uses the chat that is open. A selected session shows thin lines to its other parents and children. Near the centre of the ring, the old sessions of one project fold into one count. Rows never fold by themselves.

Removes: the loose-sessions tray, because each session now has a row under its project.

Gotchas: Tony said the old fold was "maybe too aggressive". Fold only in the ring, and only what is too small to read.

### T6. Check the page

Render the built page in a headless browser with the real sessions from the mock's data. Check each acceptance condition at 390 px and at 1440 px. Keep that data out of the repository, because it holds the names of private work.

Removes: none. This task only checks.

Gotchas: the test cannot pass Tony's sign-in, so it proves the page and not the live connection.

### T7. Simplify

Run the `simplify` skill on the tree module, the tree's server side and the journal change.

Removes: what the skill finds.

Gotchas: keep the test for the parent rules and the test for the migration.

### T8. Draft the doc updates

Update `API.md` with the tree's new answer. Close tree-rework in `STACK.md`. Write the layout's decision in `DECISIONS.md` over § tree/layout. Delete this file.

Gotchas: `DECISIONS.md` § tree/active and § tree/unlinked both name parts that this plan removes.

### T9. Compact

Handoff: the work is committed, tested and documented on `feat/harness-chat`. The release needs a restart of `kb` and `houston`. Start T10.

### T10. Release to all machines

Follow the `release-train` skill. Verify A5 live: start a test session, ask it to open one journal, then read the link from the journal service. Ask Tony to confirm the rest behind his sign-in.

Gotchas: awm/houston-plan-mode also changes Houston now. Merge `dev` before the release. If its train has already left, wait for the next one.

### T11. Debrief

Run the `debrief` skill in awm/harness-chat.

## Callouts

- The session awm/houston-plan-mode works on Houston's Events at the same time. This plan stays inside the tree, so a conflict is likely only in the shared docs and the release files.
- Links from before this release rest on an estimate, because awm did not record opens then.
- Voice, streaming replies and chat search stay on the stack. This plan leaves them alone.
- Codex reports a context limit only after its first reply. Showing the known limit earlier is a separate small fix in the Codex harness.
