# Fleet panel redesign — decisions

## card-model — 2026-11-29

**Question.** Should the board show one card per session instead of one card per task?

**Tony's words.**
> I think the abstraction into tasks added extra complexity that is not really needed. The disjoint list is probably also too complicated. We could just have one list that is filtered.

**Design.**
- Drop the task abstraction. A card is a session. Each session has exactly one card.
- Show one list of sessions. Filters narrow it. Node tiles and the seats table no longer list sessions.
- A seat is a session in that list. Its seat settings (model, effort, Remote Control) sit on its card.
- Key the card on the job, so it survives `/clear` and `resume_other`.

**Landed.** Spec item for the wireframe. The filter set is the open child topic `filters`.

## dedupe-sessions — 2026-11-29

**Question.** How do we stop sessions from appearing in task cards and again in node cards?

**Design.** card-model settles it. The single session list is the only place a session appears. A node tile shows a count of its sessions and a link that filters the list to that node.

**Landed.** Spec item for the wireframe.
