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

**Where it landed.** The mock. Not built.

## plus-share, 2026-12-21

**Question.** What does the plus do on a phone?

**Tony's words.** "The plus should function more like a share to a chat like discord and we chat". On the mock: "Chat is excellent."

**Design.**
- The plus swaps the keyboard for a panel of labelled buttons: Photos, Camera, Files, Paste image and Plan mode. The draft stays in view above it.
- While the panel is open, the plus is a keyboard button that swaps back.
- The panel shows no recent photos, because a website cannot list them.

**Where it landed.** The mock. Not built.

## chat-bars, 2026-12-22

**Question.** What goes on top of the chat on a phone, and how does Tony reach the other views?

**Tony's words.** "session title, then model and effort as sub title. Context and quota can be thin bars with different colours. Click for label, but otherwise clean?" "Can we make it 1that does a drop down to select the other views? Can this expand the top bar down fully and offer preview cards? Then I can retire in 2 clicks." "expand and collapse should preserve state." On the mock: "this is good."

**Design.**
- The top bar holds back, the title over model and effort, and one arrow button. The arrow carries the count of waiting events. The bar hides on scroll down and returns on scroll up.
- Two thin bars sit under the title: context in blue, then quota in purple. A tap shows their labels.
- The quota bar shows the used part, then a paler part up to where the week will end. The paler part turns red when the forecast passes the limit. The label says to speed up, slow down or carry on.
- The forecast compares the last 24 hours with the same 24 hours of past weeks, then scales the usual rest of the week by that ratio. The live service weights only the coming day by the weekly pattern, so a quiet Sunday reads as too slow there.
- The arrow or the title pulls the bar down over the whole screen and opens Status. The arrow goes back to the chat, and a second pull opens the view that was last open. The back button does the same from the pulled-down view, and goes to the home page only from the chat. Tony, 2026-12-23, dropping the preview cards: "lets remove the summary cards and instead just open to the status view".
- The harness logo stands before the model, and the number of running agents after it, as "+3". No number shows when none run.
- The chat's working line says what the agent is doing, then for how long. It does not say "Working".
- Stop, in that line, has a red outline and takes two taps. The first arms it for three seconds, and a quick double tap counts as one. Tony, 2026-12-23: "this needs a red outline and a confirm (2 taps, not 1)".
- Retire is a power button in the bottom bar of the pulled-down view. It asks for a confirmation above the bar, then goes to the home page. Tony, 2026-12-22: "retire needs a confirm rather than an undo".

**Where it landed.** The mock. Not built.

## status-view, 2026-12-22

**Question.** What does the Status page show, and how do the views connect?

**Tony's words.** "I liked your x of y for todo as well". "running should split bash/executions and actual agents". "intead of side tabs, lets do a bottom nav bar for mobile for the drop down during chat and for the home page. retire can be one of these buttons (with a power symbol?)"

**Design.**
- The page shows context and quota on one line each with a thin bar, then To do with its done count, Agents, Commands and Session. A tap on the quota shows the pace and the reset. Session holds the machine, the start and the run time. Agents and Commands each show how many run and for how long. "Seed new session" and "Open terminal in workspace" are at the end.
- A tap on an agent opens its chat, read only, in the same style as the main chat. A tap on a command opens its output. Tony, 2026-12-23: "agents should allow a read-only chat panel for inspection of their work". The live Status panel already reads both (`modules/status/Transcript.svelte` and `Output.svelte`), so only the look is new.
- It has no heading and no model line, because the bottom bar and the title already say them.
- The two bars travel from the top bar to their places on the page as it opens.
- A bottom bar switches Status and Exhibits and holds Retire.
- The page's scroll bar sits in the right margin and can be dragged.

**Where it landed.** The mock. Not built.

## mic, 2026-12-23

**Question.** How does dictation look in the chat, and does the agent know that a message was dictated?

**Tony's words.** "claude.ai has some indicator for audio signal and words are streamed in. they are italics at first to indicate that it is STT. also, STT messages get a custom mic marker (does the agent see this?)" "yes, please tell the agent when a message was dictated and to ask for clarification if words dont make sense and cant be guessed."

**Design.**
- While recording, the box shows a moving sound level, and the words stream in as italics after any typed text. Stop turns them plain and tidied, ready to edit. Clear drops the recording. Send sends what was heard so far.
- A message with dictated text carries a small mic in the chat.
- Houston adds a short note to such a message that only the agent sees. It says that the message was dictated and may hold misheard words, that the agent should work out the likely word, and that it should ask when a word makes no sense and cannot be guessed. The chat hides the note and shows the mic.

**For the build.** The live page already streams the words and reads the sound level (`lib/voice.ts`, `VoiceButton.svelte`). A textarea cannot show part of its text in italics, so a text layer takes its place while recording. The note must work in all three harnesses, and the page must strip it when it reads the transcript back.

**Where it landed.** The mock, without the note. Not built.
