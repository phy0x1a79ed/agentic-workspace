# Houston GUI redesign: decisions

## Purpose & Contents

One section per closed topic, in the order they closed. Open topics are in `STACK.md`. The mock is `mock/index.html`.

## typing-space, 2026-12-21

**Question.** How does the message box on a phone stop wasting space?

**Tony's words.** "Claude gives full width and uses the input space most efficiently". "As soon as the message doesn't fit 1 line. I want the. Clear button to stay. Can we also cap with scroll?" On the mock: "Chat is excellent."

**Design.**
- At rest the box is one line: share, text, mic, send. Send is a paper airplane at the far right, a disabled icon while the box is empty and a blue button with text. The mic and Send never move. Clear shows with text, left of the mic. Tony, 2026-12-23: "this keeps the order stable".
- When the text does not fit one line, the box opens. The text takes the full width, and the buttons go in a row under it. It stays open until the box is empty.
- It grows to six lines and then scrolls.
- The box is a bar over the full width, down to the bottom edge, with square corners. Its contents sit high, with space below them that closes while the keyboard or the share panel is open. The share panel has the same shade and opens as part of it. Tony, 2026-12-23: "instead of a chip, can you make this a bar? no outline on the bottom, this just owns teh bottom space".
- The box and its buttons have no outlines.

**Where it landed.** `core/plugins/houston/pages/app/src/chat/Box.svelte`.

## plus-share, 2026-12-21

**Question.** What does the plus do on a phone?

**Tony's words.** "The plus should function more like a share to a chat like discord and we chat". On the mock: "Chat is excellent."

**Design.**
- The plus swaps the keyboard for a panel of labelled buttons: Photos, Camera, Files and Paste image. The draft stays in view above it.
- While the panel is open, the plus is a keyboard button that swaps back.
- The panel shows no recent photos, because a website cannot list them.
- It has no Plan mode. Tony, 2026-12-23: "I dont actually ever press the button, I think I always just tell agents through text." Drop, for a plan, stands beside Approve.

**Where it landed.** `core/plugins/houston/pages/app/src/chat/Box.svelte`.

## chat-bars, 2026-12-22

**Question.** What goes on top of the chat on a phone, and how does Tony reach the other views?

**Tony's words.** "session title, then model and effort as sub title. Context and quota can be thin bars with different colours. Click for label, but otherwise clean?" "Can we make it 1that does a drop down to select the other views? Can this expand the top bar down fully and offer preview cards? Then I can retire in 2 clicks." "expand and collapse should preserve state." On the mock: "this is good."

**Design.**
- The top bar holds back, the title over model and effort, and one arrow button. The arrow carries the count of waiting events. The bar hides on scroll down and returns on scroll up.
- Two thin bars sit under the title: context in blue, then quota in purple. A tap shows their labels. On the desktop they sit at the foot of the title bar, which keeps its height, and take no click, because Status beside them has the numbers.
- The quota bar shows the used part, then a paler part up to where the week will end. The paler part turns red when the forecast passes the limit. The label says to speed up, slow down or carry on.
- The forecast compares the last 24 hours with the same 24 hours of past weeks, then scales the usual rest of the week by that ratio. Weighting only the coming day made a quiet Sunday read as too slow. A subscription with no past week falls back to its pace.
- The arrow or the title pulls the bar down over the whole screen and opens Status. The arrow goes back to the chat, and a second pull opens the view that was last open. The back button does the same from the pulled-down view, and goes to the home page only from the chat. Tony, 2026-12-23, dropping the preview cards: "lets remove the summary cards and instead just open to the status view".
- The harness logo stands before the model, and the number of running agents after it, as "+3". No number shows when none run.
- The chat's working line says what the agent is doing, then for how long. It does not say "Working".
- Stop, in that line, has a red outline and takes two taps. The first arms it for three seconds, and a quick double tap counts as one. Tony, 2026-12-23: "this needs a red outline and a confirm (2 taps, not 1)".
- Retire is a power button in the bottom bar of the pulled-down view. It asks for a confirmation above the bar, then goes to the home page. From that moment the chat has no message box. It says that the session retires or has ended, and Reopen brings the box back. A refused retire brings it back too. Tony, 2026-12-22: "retire needs a confirm rather than an undo".

**Where it landed.** `core/plugins/houston/pages/app/src/chat/TopBar.svelte` and `chat/WorkLine.svelte`. The forecast is `core/plugins/telemetry/src/quotas.rs`.

## status-view, 2026-12-22

**Question.** What does the Status page show, and how do the views connect?

**Tony's words.** "I liked your x of y for todo as well". "running should split bash/executions and actual agents". "intead of side tabs, lets do a bottom nav bar for mobile for the drop down during chat and for the home page. retire can be one of these buttons (with a power symbol?)"

**Design.**
- The page shows context and quota on one line each with a thin bar, then To do with its done count, Agents, Commands and Session. A tap on the quota shows the pace and the reset. Session holds the machine, the start and the run time. Agents and Commands each show how many run and for how long. "Seed new session" and "Open terminal in workspace" are at the end.
- A tap on an agent opens its chat, read only, in the same style as the main chat. A tap on a command opens its output. Tony, 2026-12-23: "agents should allow a read-only chat panel for inspection of their work".
- It has no heading and no model line, because the bottom bar and the title already say them.
- The two bars travel from the top bar to their places on the page as it opens.
- A bottom bar switches Status and Exhibits and holds Retire.
- The page's scroll bar sits in the right margin and can be dragged.

**Where it landed.** `core/plugins/houston/pages/app/src/panel/`.

## mic, 2026-12-23

**Question.** How does dictation look in the chat, and does the agent know that a message was dictated?

**Tony's words.** "claude.ai has some indicator for audio signal and words are streamed in. they are italics at first to indicate that it is STT. also, STT messages get a custom mic marker (does the agent see this?)" "yes, please tell the agent when a message was dictated and to ask for clarification if words dont make sense and cant be guessed."

**Design.**
- While recording, the box shows a moving sound level, and the words stream in as italics after any typed text. Stop turns them plain and tidied, ready to edit. Clear drops the recording. Send sends what was heard so far.
- A message with dictated text carries a small mic in the chat.
- Houston adds a short note to such a message that only the agent sees. It says that the message was dictated and may hold misheard words, that the agent should work out the likely word, and that it should ask when a word makes no sense and cannot be guessed. The chat hides the note and shows the mic.

**Where it landed.** `core/plugins/houston/pages/app/src/chat/Box.svelte`, and the note in `core/plugins/houston/src/notes.rs`.

## sessions-wheel, 2026-12-23

**Question.** How does the Sessions page show every session, what do its lines mean, and what decides its order?

**Tony's words.** "I want this to be a circle with the most zoomed in setting still a slice of teh wheel". "layout by project is sensible and unclaimed can just be called "lobby"". "we want to establish the main tree branch ("this work came from that work") vs other links from citations". "the current list is fine. messages between agents could get messy". "this is just for relative place,ment so dont be too intense". "I think the sessions page is good".

**Design.** This replaces `tree/layout` and the parents of `tree/parents` in `docs/harness-chat/DECISIONS.md`.
- The sessions sit on the rim of a gently curved wheel, by project, with the names at the angle of their branches. Time runs along the radius. One line near the top marks month, week, day and now, and the wheel is blurred above it.
- A project's name is white on a band in its colour, from "now" to the right edge. The name of the project in view stays under the time line until the next one pushes it out, and it covers the nodes that pass under it. Neighbours have clearly different colours. A project keeps the colour it got first, on every device. Houston gives a new one a colour far from its neighbours'. A project with nothing active is left out, except in a search or a selection. Warm agents are not sessions.
- A live session shows its name. A full dot needs Tony, and a ring is fine alone. Ended sessions that sit together fold into one thin line in the order of time, with a dim count. A tap opens the names. There are no filters.
- A small pie of the projects shows the place on the wheel. It grows towards the centre under a finger, and a drag turns the wheel.
- A branch means "this work came from that work". It comes first from the session that `continues_from` names (Tony, 2026-12-24), then from `basic continue` or "Seed new session", a cleared chat, a start by another session, and last the session before it in the same scope. The card then says "Same scope, not recorded".
- `basic continue` returns the old session's last journal, its open tasks and the end of its chat. "Seed new session" in Status does the same. Both record the parent and keep what they handed over.
- Likeness is the average vector of a session's journals with its project's average taken off, because otherwise everything in a project sounds alike. A session with no journal uses its first message. A project with one short session lands close to chance.
- A journal's title can name a private project, so the card and the server check titles too.
- A link is a citation, a journal that the session opened, a branch that crosses projects, or similar work. Links show only for a selected session, in solid white. Messages between agents draw nothing.
- The info button is off by default. With it on, a tap selects a session, and the wheel gathers to it and what it relates to. A link is an arc at the time its content was written, with a dot on the line of the session that wrote it. The current one is bright and thick, and the others are dim.
- A card at the bottom has one page per join, branches included, with what the join holds. A sideways swipe or the arrows go round them. The count sits between the arrows, and the button says Open.
- Order: alike projects sit side by side round the circle, and alike families of sessions within a project. Newest first within a family, so that no branch crosses. A new project or family slots in beside its closest match, and a full sort runs once a week at most.

**Where it landed.** `core/plugins/houston/pages/app/src/home/`, and the parents and the order in `core/plugins/houston/src/tree.rs` and `tree/likeness.rs`. The mock in git keeps samples.

## systems, 2026-12-23

**Question.** How does Tony see the health of every machine, service and model from his phone?

**Tony's words.** "I need to be able to monitor full system health." On the button's name: "Systems". On the whole mobile mock: "this looks like eveytrhing".

**Design.** Systems is the third button of Home's bottom bar, with a network icon. It replaces Machines and holds the settings. Its views are tabs at the top.
- Resources has one chart per machine on one shared hour. CPU is a bright line over a grey memory fill, with temperature. Slants mark a time with no signal. A touch moves one line across every chart and names the biggest processes then, with their sessions. Bars for network, disk and GPU memory average five minutes and open into charts. The network and disk bars have one fixed scale on every machine, so they compare: download is full at 1 Gbit/s, upload at a tenth of that, and disk at 500 MB/s. Download and upload are two thin bars.
- Network is a ring of machines in the groups Personal, Service, Lab and HPC. Each machine has one load bar in three parts: outsourced jobs in blue, agents and awm in green, and the rest of the measured load in grey. A cluster's bar is instead how much of its fair share Tony's group used lately, where 100% is exactly the share, checked once an hour. The load of a cluster's login node says nothing, so it never shows. A pair of machines has one even line, white for SSH and grey for a service. A connection that does not work has no line. A tap on a machine shows only its outgoing links, thicker toward the machine they reach, and its details below: the load, the outsourced work, the cores and memory, and a link to its Tailscale page. The ring already shows its connections, so no text repeats them.
- Outsourced jobs are listed under the ring by the session that sent them. A tap on a job or a session draws dotted blue lines that flow from the machine that supplies the compute.
- Services has a row per service, key services first, and a dot per machine. Edit chooses which services show, and a count names the hidden ones and any that are down.
- A tap on a dot in Services names its machine and brightens its column.
- An outsourced job shows its time against the estimate, because no job reports true progress. A cluster's fair share is read only over a login that is already open.
- Models has a section per harness, with its quota, its default model and the logins that need a hand. OpenRouter credit and the state of the local model are separate rows.
- The bottom bar has no notification dots. The menu's order is Resources, Network, Models, Services, Trilium, Account. Account holds the 2FA approval and Sign out. Trilium opens in a new tab. A phone keeps the last three under one tab, More.
- Houston holds the figures of Systems ready and compresses its answers, and the page reads them as it starts. A tab opens with its figures and waits for no machine.

**Where it landed.** `core/plugins/houston/pages/app/src/systems/`, on the hour of history in `core/plugins/telemetry/src/history.rs`.

## new-session, 2026-12-23

**Question.** How does Tony start a session?

**Tony's words.** "I think shojld be pretty standard". "animation can be up intead, like curtains". "for the new agent, can you try a pair of intense eyes?" On the efforts: "need to be dynamic". On the whole mobile mock: "this looks like eveytrhing".

**Design.** This replaces the form of `cases/new-session` in `docs/harness-chat/DECISIONS.md`.
- The New button is a pair of eyes traced from Tony's reference drawing. Home goes up like a curtain to show the page, and Back brings it down.
- The page is an empty chat with the keyboard up. The first message starts the session. No project is asked for.
- A line above the message box says what the session will run on, from the last choices. A tap on it opens machine, model and effort where the keyboard was. Models sit under their harness with the quota left. Each family shows once, by name, and means its latest version. Tony: "no versions, just latest like claude code". The efforts are the ones the chosen model offers.
- The placeholder is a short welcome filled from what Houston knows, so it costs no tokens. It changes at each opening, and a line comes back after 20 others at the earliest.
- "Seed new session" in Status opens the page with its parent on it, which can be dropped. "New session here" in Network opens it on that machine.
- A draft stays when Tony leaves the page.
- Tony may start a session above High effort. Agents stay capped at High, so only the Houston service may pass the limit.

**Where it landed.** `core/plugins/houston/pages/app/src/new/`, `ui/eyes.ts` and `core/plugins/houston/src/start.rs`.

## exhibits-screen, 2026-12-23

**Question.** Where do an agent's questions, plans, approvals and files go?

**Tony's words.** "lets just drop file browser, diff, and terminal (move terminal to somewhere else that's global and have an "open terminal in workspace" button in status." "so all are exhibits". "do not have a banner above text entry for questions." "when anwered these should be filled in so that the chat can read consistently".

**Design.** This replaces the Events and Files tabs of `docs/harness-chat/DECISIONS.md`.
- Exhibits, beside Status, is a gallery of the project, whose first group holds what waits for Tony. `docs/exhibits/DECISIONS.md` has its design.
- The chat shows a question or a plan as one line, which opens the entry itself. An answered line is filled in. The agent withdraws a question that the chat has answered.
- The count of what waits is on the arrow and on Exhibits.
- There is no file browser, diff or editor. A file or picture that an agent shows still opens.
- A terminal belongs to a scope, or to a machine when it opens from Network. It folds below the chat on a desktop, and takes the place of the message box on a phone. Each is its own tmux session, so it is still there after it closes. The down arrow and Ctrl+D at a prompt both leave it running. The power button ends it, here and beside the button in Status. A scope's terminal ends with the last session of that scope.

**Where it landed.** `core/plugins/houston/pages/app/src/panel/`, `core/plugins/houston/src/term.rs` and `core/plugins/houston-node/src/pty.rs`.

## desktop, 2026-12-23

**Question.** How do the same parts sit on a wide screen?

**Tony's words.** "3, always". "can we move these to the top? and make them look more like desktop nav bar?" "desktop tabs should look lik ethis when they border the chat window". "scroll bar always visible". "lets go with 2", on the eyes.

**Design.** This replaces `columns` in `docs/harness-chat/DECISIONS.md`.
- Three columns show from 1100 px: Sessions or Systems, the chat, then Status or Exhibits. An open exhibit covers the last two, as `docs/exhibits/DECISIONS.md` § desk-layout says. The side columns are a shade darker, so no line divides them, and their edges drag. The phone's own parts are laid side by side by the class `desk`.
- One bar across the top holds the names of the views. A tab is as wide as its label, and the tabs of a column sit at its right. The left column folds away to its eyes, and the page remembers that. A tab with an arrow slides out of the column's edge, under the wheel's three buttons, while the mouse is near. When the column is folded, the tab slides out of the screen's left edge. An open tab beside the chat ends straight at the column's edge with one round corner. The Systems tab carries the name of the view that was open last, and a click opens that view. Its arrow opens a menu of them.
- The model stands in a thin strip under the title. The strip blurs the chat behind it in three stacked panes.
- New session keeps the message box at the bottom and puts machine, model and effort in the right column.
- New is only the pair of eyes, on phones too. On a desktop they are closed and open under the pointer. The lids move and the iris follows them up. Closed, an eye is one thick curved line. On a phone they stay open and blink on a press.
- A round button to the newest message rises from the message box while Tony scrolls down.
- A cut session name shows in full under the pointer, over the chat if it needs the room.
- Enter sends, and the plus opens the file picker.

**Where it landed.** `core/plugins/houston/pages/app/src/App.svelte` and `app.css`.
