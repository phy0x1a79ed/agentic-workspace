# Houston GUI redesign: stack

Goal: redesign Houston's GUI, walked through screen by screen with Tony. Decisions go in `docs/houston-gui/DECISIONS.md`. Earlier decisions are in `docs/harness-chat/DECISIONS.md`, and the interfaces are in `docs/harness-chat/API.md`.

## Current

systems

## Waiting on the user

- status-requests: Tony's requests for the Status page.
- run time in Status: from the start of the session, or only the time the agent worked. The mock shows the time since the start.
- systems: the look of the four views, and which other settings go in Models.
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
  - status-requests: "Im going to also make some requests for the status page". Done in the mock: context and quota on one line each, no Now section, a run time (the time since the start). Tony, on the filter row: "live should just get more focus. full sessions are viewable but diminished", "lets just remove needs you". The row is gone. A live session shows its logo and name, and an ended one only its small dot and thin branch ("dont name non-active sessions"). A tap on that dot shows the name, a tap on the name opens the session, and a search lists the names. Time is one radial cut near the top with a tick each for month, week, day and now ("no hour"), from edge to edge, and the wheel is blurred above it (Tony's sketch, "as a slice with ticks where the text should go", then "blur rather than hide the backgound under this"). A project's name is white on a band in its colour ("to more obviously separate projects"), from "now" to the right edge ("so it doesnt interfere with tree"). No row has times or states: "this should be visual from the tree structure. exact numbers are available in session status". He raised pins and dropped them in the same comment. On the dots: "colour already indicates project. so we want to use small dots for done, filled dots for needed, and rings for live agents that are fine to leave alone".
  - systems (was control): "remove this bar. settings added to bottom as another button -> or maybe we fold into machines. machines will need to be renamed. "Control"?" Mocked: Home has no top bar, the search sits beside the filters, and Machines is Control, with Settings as its last row. Tony, 2026-12-23, on the button's name: "Systems". Settings is still its last row, and he has not said yes or no to that.
    - Tony, 2026-12-23, on the page: "I need to be able to monitor full system health." "I dont think the current view is sucessful, beyond the system resources in the screenshot I sent you." The screenshot is the Trilium fleet status: per machine, graphs of CPU with memory and temperature, network and each disk.
    - His questions: "if a machine just died, I need to some information to reason about what happened. did an agent just run a local process that broght the box down? what other boxes can I start agents on to rescue the failing box?" "what capabilities does each box have and how are they connected. how are key systems like those on alcor doing, etc." A dead machine "was just 1 example", so do not shape the page around it.
    - The four views, 2026-12-23: Resources, Network, Services and Models. Tony: "resources would be the charts of each machine's usage", "connections i think can be redone. It is more liek a network map", "4 can be general models screen? this is where settings I think would go. settings can go in the other groups as well, I just think most settings would be here". Models holds the quota with each company and the machines logged in to it, so it replaces the usage tab. The separate Settings row and page are gone.
    - Mocked, not yet reviewed. Resources: one chart per machine on one shared hour, with CPU as bars and memory and temperature as lines. A touch moves one line across every chart and names the biggest processes then, with their sessions. Tony, 2026-12-23: "no signal should be more obvious... slants?" and "horizontal summary bars for current (moving av) network activity, disk load, and accelerator (GPU) load? -> these become actual graphs once expanded". The bars average five minutes. The GPU bar is its memory ("GPU load should prolly be primarily memory"). Opened, its chart has memory as the line and load behind it. Network: a map with one curved arrow per direction. Tony: "curved edges snce connections are directional. and we have ssh/service edges right?" A grey arrow is an SSH login and a purple one a service key, as `edges.yml` has them. Dashes mean off or not connected, and amber a login that ran out. An icon says what a machine is (server, desktop, laptop, cloud, cluster), with no text for it ("remove this, use the shapes instead. can these be icons?"). Each node's `edges.yml` holds only its own edges, so the build must join every node's list. The page's `fleet` read comes from alcor, so check that its edge list is whole. A tap on a machine shows its links by kind, what it can run, its key systems and its actions. Services: a list with a row per service, key systems first, and a dot per machine. Tony: "services vertically and listted. machines horizontally and just dots, prolly without labels. can also consider grouping machines". The machines are in three groups, each under one small icon, and a tap on a row names them. Backups are below. Models: a section per harness ("to be clear, this is harness. so codex goes here"), so Claude Code, Codex and DeepSeek. DeepSeek shows its credit ("there's info to be had here"), which `harness-ds allowance` reads, and its local model. Each has its quota, its own default model ("defaults per provider?") and only the logins that need a hand ("only showing not logged in or expiring soon here").
    - Outsourced work is in Network. Tony: "can we work in outsourcing status here? I hope for that to be the general way agents run large amoutn of compute since it distributes it across the netowrk". A blue ring round a machine is the share of its slots in use. Below the map is a list of jobs, each with its session, from and to, and progress. A tap on a job shows its path. For the build: `outsource providers` gives slots, and `status` one promise. No verb lists every job, and none gives progress.
    - Two batches of Tony's comments, 2026-12-23, built, checked and answered on their threads. Network: outsourced work (rings, job list, a job's path), lines that thicken toward the machine they reach, and like machines together. Then "lets try a circos plot?": the machines sit on a ring in groups, and an inner track shows busy slots. The groups: "I have my machines, service machines, academic lab machines, lab clusters". Services: a row each, dots per machine, in the same groups. Models: named by harness, with OpenRouter credit apart from the local model's state: "active, vs ready, vs GPU occupied, etc". Resources: memory is a dim grey fill, CPU a bright blue line on top. Lines on the ring are solid, in one shade for SSH and a darker one for service, and a connection that does not work has no line: "dont colour the edges too", "this is no edge", "can we do shades rathe rthan colour?". Machines have no icons. "no notification dots please" on the view names. Board: Systems has its own row, with all four views open.
    - Asked: which machine belongs to which group. The private copy holds a guess.
    - Asked, not answered: whether the map starts with every connection or only the problem ones; whether mizar's two backups are meant to be off (both off, last run Nov 5 failed, chinook settings incomplete); which other settings go in Models; whether Resources shows his real machines, with five minutes of history.
    - Open: Sign out needs a place.
    - For the build: "disks are currently mounts I think, but should be physical drives where possible". They are: `disks()` in `core/plugins/telemetry/src/metrics.rs` gives one row per mounted device. Group them by the drive in `/sys/block`, add up their use, and read load from the drive's own line in `/proc/diskstats`.
    - For the build: `harness-ds models` says only that the local model is available. Its server's `/status` tells stopped, starting, ready and busy apart, with a reason for busy (`core/plugins/dsh/src/catalogue.rs`). Active, meaning it answers a session now, needs a new state there.
    - For the build: a node keeps five minutes of samples in memory, and alcor holds a copy only while someone watches (`core/plugins/telemetry/src/metrics.rs`), so a dead machine leaves no history. `core/plugins/cch/src/memwatch.rs` already names the biggest processes with their sessions, but only for a low-memory warning.
    - Tony, 2026-12-23, on the dots on the Sessions and Control buttons: "lets remove these dots until I have a case for them. the current cases will ahve these dots bascialyl permanently active". Removed from the mock.
  - usage-tab: "lets add usage tab to stack". A third overview on Home, with each harness's weekly quota and whether it will last the week. Now part of Models in systems.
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
- sessions-wheel, with its topics parents, meaning and order
