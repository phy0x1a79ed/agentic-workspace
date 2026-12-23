# Houston GUI redesign: stack

Goal: redesign Houston's GUI, walked through screen by screen with Tony. Decisions go in `docs/houston-gui/DECISIONS.md`. Earlier decisions are in `docs/harness-chat/DECISIONS.md`, and the interfaces are in `docs/harness-chat/API.md`.

## Current

meaning

## Waiting on the user

- order: whether the similarity order looks right on his real sessions.
- sessions-wheel: whether the curve is right.
- status-requests: Tony's requests for the Status page.
- meaning: what a branch means, and how links across branches and projects show.
- run time in Status: from the start of the session, or only the time the agent worked. The mock shows the time since the start.
- control: the name, with Settings folded in.
- Sessions icon: three plain bars, and the bolder OpenAI mark.
- exhibits/design has not been told that questions, plans and approvals are exhibits. Tony has not answered whether this session may pass such decisions on.
- events-files: waits for exhibits/design and dataviz/standard. Tony, 2026-12-22: "I think we can wait for the other sessions and move on to the home page".

## Preferences

- 2026-12-21: Tony guides the design. Propose or change nothing before he has walked through it.
- 2026-12-21: One question per message, in plain chat text, short enough for a phone.
- 2026-12-21: "no outlines unless needed", as a general rule for every view.
- 2026-12-21: Iterate each view as a mock artifact before any build. The source is `docs/houston-gui/mock/index.html`, shown at https://claude.ai/artifact/NeHAfwzAVUzaByfCXRpGEp
- 2026-12-23: Keep replies short. Tony has the mock's link, so do not send it again.
- 2026-12-23: Tony comments on the mock itself. A comment's anchor can be wrong, so read which control he means. Fix, update the artifact, reply, resolve, commit and push.
- 2026-12-23: "can we have a live mock, tehn a place/card/main prop for each view?", "with some indicator or flow as to how navigation works between each". "the mock pages need to be larger and not images so that I can point to things and edit them". The mock is a board with one full-size live phone per view, by level, with arrows for the taps. `mount` makes a phone from the template, and its parts are named by an `i` attribute, so that no id occurs twice. Add each new view to `LEVELS` and `FLOW`. A phone in use keeps its state across an update, so extend `snap` and `restore` when a view gains state.
- 2026-12-23: "rather than a card, make this a full width space with toip and bottom bars". Applied to every page: full width in the shade of the chat, between two bars in the shade of the message box. "the live button should look like a tab, connected to the content space itself": the open view's button hangs from the page in its shade. A confirm is a speech bubble that points at its button.

## Stack

- walkthrough: "redesign the GUI? I will walk through it with them"
  - events-files: "lets just drop file browser, diff, and terminal (move terminal to somewhere else that's global and have an "open terminal in workspace" button in status." The Events and Files tabs become one Exhibits screen. Not mocked yet. The support session's topic events/organization (`docs/harness-chat/STACK.md`) moves here and to awm/exhibits. Tony on this session's part: it "continues with the supporting infrastructure around".
    - questions: "so all are exhibits". "questions maybe mark key decisions and should be added to teh overall exhibit view. Id be permissive and place approvals there too as part of the journey that produced the outcome of that session. just need to be careful that when the agent doesnt need it, the infrastructure doesnt get in the way." A session with no exhibits has no Exhibits button.
      - Tony, 2026-12-23: "do the notification dot with number on drop down button. do not have a banner above text entry for questions. I think agents should also be able to withdraw questions if they become answered. The question basic tool should be clear that it gets echoed in chat so the agent doesnt have to echo it themselves. Goal here is have questions/decisions async so that the agent can continue working, but not disrupt natural conversation".
      - Mocked: Houston puts each question in the chat as one line. A tap opens Exhibits at that question. An answered or withdrawn one shows the whole question with the outcome under it. Tony, 2026-12-23: "these should open the exhibits viewer to the question rather than expand here. when anwered these should be filled in so that the chat can read consistently".
      - For the build: `basic withdraw` exists. The text of `basic ask` (`core/plugins/houston/src/basic.rs`) must say that Houston shows the question in the chat, so the agent does not repeat it, and that the agent withdraws a question that the chat has answered.
    - plan-mode: "I dont actually ever press the button, I think I always just tell agents through text." The button leaves the share panel. It was also the only way to drop a plan, so Drop goes beside Approve.
    - harness-logo: "Can I get a logo for each harness to the left of the model name?" Mocked.
    - terminal: the global place for the terminal, and the button in Status.
  - sessions-wheel: "I want this to be a circle with the most zoomed in setting still a slice of teh wheel. we can do a bit of hacking though since once the circle is hidden we no longer have to actually fit all tasks along the circle. A small minmap of where we are on the circle would be nice too and this will make it where we prolly dont have to zoom." Mocked 2026-12-23. Tony then: "tree curvvatgure is too much, gentle curve", with the names at the angle of their branches, and for the map "a pie chart of colours that match the projects is sufficient here. the indicator can be a lit arc instead". The pie is small in the corner, and "on click and drag, this should move towards the center and become larger so that I can touch and interact with the bottom right parts". For the build: it replaces the straight rows and the zoom of tree/layout in `docs/harness-chat/DECISIONS.md`.
    - parents: "you may not have to use houston's current tree since I think it's flawed, lets talk about this". What makes one session the parent of another. The mock keeps its sample sessions until this is settled. Tony first asked to "pull and use my live tree". Real names go only into the private mock page, never into git.
      - Tony, 2026-12-23: "layout by project is sensible and unclaimed can just be called "lobby" which is accurate".
      - Tony, 2026-12-23, on a new session that he asks to continue another's work: "currently not tracked as a branch or child, but the relationship is obvious". Decided: "basic gets a continue helper that pulls some seed context. additionally, the chat status page has a "fork" button". Tony then named the button "Seed new session". Both record the parent. The helper returns the old session's last journal, its open tasks and the end of its chat. Handoff or branch follows from whether the old session has ended.
      - Cause: agents list a scope's journals, search, or read the old chat file, and `tree.rs` counts none of these.
      - Open: whether a journal that a session read still places it, whether a guessed parent shows as a dotted line, and work that crosses projects.
    - meaning: "we need to discuss what the tree actually means. and how to show cross relationships". Next topic. Known so far: the project places a session, "lobby" holds the unclaimed ones, `basic continue` and "Seed new session" record a parent, and today a citation or an opened journal can place a session (`docs/harness-chat/DECISIONS.md` § tree/parents). The agent's proposal, not answered: a branch means only "this work came from that work", and what a session read shows only when it is selected. A parent in another project never places a session today, so work that crosses projects breaks into separate trees.
      - Tony, 2026-12-23: "read journals to understand what was decided before for edges". "we want to establish the main tree branch ("this work came from that work") vs other links from citations".
      - Found: `docs/redux/sessions.md` R16 (2026-11-03) had two kinds of edge, a hard one "started by" and a soft one "built on" for citations. `tree/parents` (2026-12-18) then ranked them in one list, cited > opened > started > same scope, so a citation places a session. Of 100 sessions then, 46 took their parent from a citation or an open.
      - Proposed, not answered: back to the two kinds. Branch: continued or seeded, cleared, started, then the same scope. Link: cited, opened, and any branch that crosses projects. Asked: whether the same scope stays as the last resort.
      - info: "new toggle button here for info. default off. toggle on means selecting a session shows its releationships and other relavent sessions". Mocked: the wheel gathers to the selected session and what it relates to, with branches in colour, every other link in solid white ("dashed and dotted prolly doesnt mean much here. we can just do solid white only"). A tap on a related session walks on, a second tap on the selected one opens it, and an empty spot goes back.
      - arcs: "I think this can just be an arc based on when the link content was created (like when the journal was written)". Mocked: a link is an arc at the time its content was written, with a dot on the line of the session that wrote it.
      - Tony, 2026-12-23: "what can draw these lines? only journal citations?", "what decides ordering inthe main tree?". Answered: citations, opened journals and branches that cross projects draw lines, and messages and similar work could. Proposed, not answered: a fixed place on the wheel for each project, in the order it first appeared. Today a new session moves its whole project (`layout.ts` `rank`).
      - sources: "the current list is fine. messages between agents could get messy. we can add more later as they are discovered through usage." Lines come from citations, opened journals, branches that cross projects and similar work. No messages.
      - order: "we need to try and order projects wrt each other and sessions within a project by similarity, somehow...". Then, on the plan below: "this is just for relative place,ment so dont be too intense in trying to figure out exact semantic distance across all joirnals. once a week i sfine. your suggestions are sensible", "give it a shot".
        - Likeness of two sessions: how close their journals are in meaning, from the vectors that the journal service already stores for search, plus a boost for each recorded link. A session with no journal uses its first message.
        - Projects: as alike as their closest sessions. The order goes round the circle and puts alike projects side by side.
        - In a project: families of sessions by likeness, and newest first within a family, so that no branch crosses. The end families lean towards the neighbour project they are most like.
        - Steady: a new project or family slots in beside its closest match, and nothing else moves. A full sort runs once a week at most.
        - Tried 2026-12-23 on the last 30 days: 122 sessions in 14 projects, with the private ones left out. It takes two seconds. Neighbours are far more alike than in a random order, also within awm, where the sessions on seats, on the control panel, on the browser and on Houston each came together. Subtract the average journal of the project first, or everything in it sounds alike. A first message places a session that has no journal. A project with one short session has little to go on, so its place is close to chance.
        - The private mock page now shows these real sessions, their branches and links. The mock in git keeps its samples. Waits for Tony's look at the order.
        - For the build: a journal's title can name a private project, so the card must check titles too.
      - runs: "there's a long run of sessions. maybe an arc with some dim label liek "13" sessions? maybe not arc but some collapsed line form that follows these sessions. remove dots. this essentuially draws jus thte linage". Mocked: ended sessions that sit together fold into one thin line in the order of time, with a dim count beside it. A live session branches off it where its parent stands. A tap opens the run to its names. This replaces the dot per ended session.
      - pinned name: "The project label should freeze here so that we see what project this is. it is kicked out by the next project label". Mocked: it stays just under the time line.
      - "warm agents are not sessions". Houston's list already skips them (`core/plugins/houston/src/sessions.rs`). Only the trial's script had them.
      - quiet projects: "if a project has no active sessions, it can be ommitted". Mocked: it shows only in a search or a selection. For the build: give neighbours on the wheel clearly different colours.
      - card: "this is an open button. separate the 2 of 4. the title is redundant with card title". Mocked: the arrows with the count between them, and a plain Open button.
      - contents: "I think being able to click on to actually see what the conenction's contents are is important", then "yes, that's nice". Then "clicking the line is too hard. can we get a sort of cyclic horizontal scroll to go across each of the joins of the selected session? including the main branches. highlightin each as they are selected". Mocked: a selected session has a card at the bottom with one page per join, in the order of the wheel. A sideways swipe or the two arrows go round them, and each lights its line and turns the wheel to show both ends. For a link, the journals read, and whether each was cited. For a branch, the first message and what was handed over. For similar work, what the two share. For the build: `basic continue` and "Seed new session" must keep what they handed over, and the journal's read log already tells an opened journal from a listed one.
  - status-requests: "Im going to also make some requests for the status page". Done in the mock: context and quota on one line each, no Now section, a run time (the time since the start). Tony, on the filter row: "live should just get more focus. full sessions are viewable but diminished", "lets just remove needs you". The row is gone. A live session shows its logo and name, and an ended one only its small dot and thin branch ("dont name non-active sessions"). A tap on that dot shows the name, a tap on the name opens the session, and a search lists the names. Time is one radial cut near the top with a tick each for month, week, day and now ("no hour"), from edge to edge, and the wheel is blurred above it (Tony's sketch, "as a slice with ticks where the text should go", then "blur rather than hide the backgound under this"). A project's name is white on a band in its colour ("to more obviously separate projects"), from "now" to the right edge ("so it doesnt interfere with tree"). No row has times or states: "this should be visual from the tree structure. exact numbers are available in session status". He raised pins and dropped them in the same comment. On the dots: "colour already indicates project. so we want to use small dots for done, filled dots for needed, and rings for live agents that are fine to leave alone".
  - control: "remove this bar. settings added to bottom as another button -> or maybe we fold into machines. machines will need to be renamed. "Control"?" Mocked: Home has no top bar, the search sits beside the filters, and Machines is Control, with Settings as its last row. Waits for Tony's yes on the name and the fold.
  - usage-tab: "lets add usage tab to stack". A third overview on Home, with each harness's weekly quota and whether it will last the week.
  - new-session: the page behind New.
  - home: "the main page should be tabs of different overviews, which is the session tree, and machines. I dont think events are productive here." "I can only think of sessions (tree) and the machines including services and health, etc." Mocked: a bottom bar holds Sessions, New and Machines. Search and settings are at the top. Asked: whether usage, with the weekly quotas, is a third overview. The tree keeps its rows and gains a harness logo and a state line. Machines opens with what is wrong, then one row per machine, then Services and Connections folded. Each machine has the global terminal. The ring view of the tree is not in the mock.
  - quota-rule: "Can it be smarter and factor in weekly trends?" The rule is in `DECISIONS.md`. It needs a change in `core/plugins/telemetry/src/quotas.rs` when the build starts.
  - bars-hide: "Top and bottom search and tabs bars should hide." Covers Chrome's address bar and the home tabs. The page scrolls inside itself, so Chrome never hides its bar.
- desktop: "At the end of all this, we can make a pass at the desktop versions too."

## Workers

These are sessions Tony drives himself, not workers of this one.

- awm/exhibits (`exhibits/design`): how the Exhibits screen works, and the information representation behind it.
- awm/feat-dataviz (`dataviz/standard`): the templates for each exhibit.

## Closed

- typing-space
- plus-share
- chat-bars
- status-view
- mic
