# Houston: decisions

One section per closed topic, in the order they closed. Open topics are in `STACK.md`.

## scope, 2026-12-17

**Question.** What does the chat take over from Remote Control, and for which sessions?

**Tony's words.** "Yeah, the idea is full replacement." and "if we can just get like a web view on a website, that's good enough. Sorry, that's a mobile view."

**Design.** One chat for every session on every node, for all three harnesses, Claude Code included. It is a website with a mobile view, and no native app. Remote Control stays on for Claude sessions as a fallback until Tony says to turn it off (recommended, and he did not object).

## front-end, 2026-12-17 (tentative: "expect refinements and changes")

**Question.** Adapt the DeepSeek front end, lift parts of it, or build our own, and in what shape?

**Tony's words.** "you've really struggled with React ... That's why everything is in Svelte. So maybe that's another point towards greenfielding." "this plugin that we are designing is itself a hub of plugins ... These are not AWM plugins. We do not want an AWM release on each update." On the name: "Houston after the NASA mission control centre".

**Design.**
- A new awm plugin, `houston`, in Svelte, with its own release. Nothing of the DeepSeek client is adapted. A few hundred lines of its plain TypeScript (terminal colours, streaming markdown) may be copied under MIT.
- Houston is a hub of its own modules. First modules: chat, session tree, question, model and effort, new agent.
- Modules never call each other. They post to a shared message board, started from Dex's `space.ts`. Standing facts replay to a module that arrives late.
- A module is swapped in an open page, with no awm release, and its previous version is kept.

## cases/send-and-read, 2026-12-17

**Question.** How do replies appear, and what does a message sent mid-turn do?

**Tony's words.** "we can just do whatever the harness supports, right?" "for the other ones that can actually stream, we should let them stream." On a message sent mid-turn: "like A, but maybe a smarter A. Like if we can't do smarter, then just like next turn or next step is fine. We probably don't want B." "we also do want like a force now button that Claude also has."

**Design.**
- Houston shows what each harness gives. Codex and DeepSeek stream word by word. Claude's messages appear whole, and streaming them is later work.
- A message sent while the agent is busy goes in at the harness's own next good point, without stopping the agent. Houston does not hold it to the end of the turn.
- A waiting message has a "force now" button. Stop is a separate button.
- The session tree posts "selected" to the board, and chat loads the latest page from that machine. A sent message shows sending, then received. One "working" line folds the steps. A reconnect asks only for what it missed.

## cases/images-and-files, 2026-12-17

**Question.** How do files go both ways, and does the chat keep a copy or a link?

**Tony's words.** "I think Houston's tool should be called basic. And it should replace these functionalities in the specific harnesses. We can just like soft block that and just say, please use basic instead of your normal tools." "instead of temp folder, it links like a real file path, and then if it changes, it changes. If it's gone, it's gone." "I do want option B".

**Design.**
- Houston gives agents one tool, `basic`, in all three harnesses. It replaces the harness's own version of each thing it covers, starting with showing a file. A harness's own tool is soft-blocked: the call is refused with a line that says to use `basic`.
- A shown file is a link to its real path on its machine. No copy is kept. The chat shows the file as it is now, and says so when it is gone.
- A file from Tony lands as a real file on the session's machine, and the agent gets its path.
- Images show in the chat. Other files show as a card.

## names, 2026-12-17

**Question.** What are Houston's parts called, so that they are not confused with awm plugins?

**Tony's words.** "let's lock in Houston modules and they fill slots." "AWM has plugins that offer services while Houston has modules that fill slots."

**Design.** awm has plugins that offer services. Houston has modules that fill slots. Where the slot does not matter, say only "module".
