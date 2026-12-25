# Houston Exhibits decisions

## Purpose & Contents

Record each topic Tony closes, the question it answers, his words, the design and where it landed. Keep open questions in `docs/exhibits/STACK.md`.

## bug-fix — 2026-12-23

**Question.** How does Houston collect the information for a bug fix's symptom, diagnosis, plan and fix?

**Tony's words.** “there should be a protocol, and maybe a lot of that already exists now. And then the protocol should probably be sufficient to build the data structure.” On the record written when investigation ends: “this is basically plan mode... I guess that works. if no plan mode we get a debrief at the end. if nothing, then well, nothing is recorded except for the transcript”

**Design.** Houston builds the exhibit from records the existing protocol already writes. Three levels:

1. Plan mode ran: the plan file is the decision record at the end of investigation (symptom as issues, diagnosis, the chosen action), and the debrief journal records what was done. The plan is a node that opens the plan doc.
2. No plan mode: the debrief journal alone.
3. Neither: only the transcript exists.

The layout question (one document or objects on a canvas) moves to the **layout** topic. The mock showed the document form in an Exhibit row. Tony dropped that row when the gallery closed (**gallery**, 2026-12-24): “We can drop the bug fix and bug fix gallery views.”

**Landed.** Design only. Mock in https://claude.ai/artifact/NeHAfwzAVUzaByfCXRpGEp, version 1798063637-b924.

## feedback — 2026-12-24

**Question.** What does Houston capture when Tony taps a spot in an exhibit and comments?

**Tony's words.** “yes. for visual assets, the agent should also be able to request an image patch of that area”

**Design.** A tap captures the exhibit and the spot: in text, the sentence with a little before and after; in a figure, the mark and its data row; in HTML, the element and its text. The comment posts to the chat as a quote with a link back to the spot, and the agent gets the same spot as data. For a visual exhibit the agent can also ask for an image of the area around the spot.

On an HTML page a tap must still work the page, so a button in the header switches commenting on. A comment made while a plan waits is held until the plan has its answer, because a message would reject the plan.

**Landed.** `core/plugins/houston/src/comments.rs`, `src/sealed.js` and `pages/app/src/lib/spots.js`. `docs/harness-chat/API.md` § Comments has the form.

## gallery — 2026-12-24

**Question.** How is the Exhibits page laid out? This replaces the circular tree from **overview**.

**Tony's words.** “the tree view is maybe an exhibit of itself that we add later … something more like a gallery view would be better … at least 2 levels here, one for general groupings, and then a gallery view within each group that the agent can push new items onto or update existing ones. So the order within a group matters.” On switching groups: “groups are like a hidden panel … tied to the zoom … two levels of zoom … If we zoom in, the cells of the gallery kind of grow a little, and then the group view on the left disappear.” The bar “is linear up and down, but looping … only when there's enough groups … the selected group is like the one in the middle … when I touch the slide, the names of the groups expand.” Accepted: “This looks good. Let's implement it this way.”

**Design.**

- Two levels: groups, and in each group a gallery in the agent's order. The agent pushes a new item or updates one in place. Questions and approvals are the first group.
- Two zoom levels. Zoomed out, a narrow bar of group icons stands on the left and the gallery has three columns. Zoomed in, the bar goes and the cells grow to two columns. A pinch moves between them.
- The bar shows icons only. A touch widens it over the gallery to show the full names.
- The bar scrolls up and down and loops when the groups more than fill it. The group in the middle is the selected one: its icon grows, and a mark sits at the middle.
- Each group has an icon and a name, both chosen by the agent. The icons are Tabler's (**first-version**).
- The circular tree becomes an exhibit of its own, later (**tree-exhibit**).

**Landed.** `core/plugins/houston/pages/app/src/panel/Exhibits.svelte` and `Cell.svelte`. Mock: the Exhibits card of the Pull-down row in https://claude.ai/artifact/NeHAfwzAVUzaByfCXRpGEp, version 1798099096-c939.

## first-version, 2026-12-24

**Question.** What remains to settle before planning the build?

**Tony's words.** On icons: “The agent can use semantic search, but it must choose an explicit icon each time.” On scope: “I think we can make a pass at all of that in one go. I don't see a point in delaying the implementation. At worst, it gives us or exposes issues that we can work on in the next session. It doesn't have to be perfect.” On an exhibit from another scope: “I'd like to go for live.”

**Design.**

- Icons are Tabler outline icons: 5,654, MIT, each with a category and tags in `icons.json` of the npm package `@tabler/icons`. The agent searches them by meaning, then names one explicitly for each group. awm never picks for it.
- The gallery holds the project's exhibits that the scope's mask exposes. Every session in the scope shares it.
- The first group, Questions and approvals, holds only the open session's own. It is the one group that differs between sessions of a scope.
- The gallery opens on the group that was open last in the project, and the browser remembers it. Questions and approvals opens only in a project with no such group yet.
- A new item goes to the top of its group unless the agent gives a position. An updated item keeps its place and carries a dot until Tony opens it.
- Tony cannot rearrange or hide items. The agent keeps the order.
- Cells show real previews: the image, the top of a document, and the HTML page itself, live and in small.
- An exhibit from another scope follows the live file. When that scope merges or goes, the exhibit follows the merged copy.
- One build covers all of it: gallery, agent tool, full screen, comments on text, images, figure marks and HTML elements, exhibit links in questions and approvals, exhibits from other projects, and the wide desktop layout. A rough first pass is fine.

**Landed.** All of it, in one build on 2026-12-24. The parts are named under **present**.

## present, 2026-12-24

**Question.** How does an agent show things beyond the chat, and who owns them?

**Tony's words.** “the tree should be a project level data structure. And scopes kind of just mask that.” “within a project, you can't add the same thing twice. You can only move it … a scope within a project is really like a version of the project.” “nothing gets through the mask until the agent explicitly exposes something”, and “the mask should be discarded when the scope is merged in.” On links everywhere: “a pretty encompassing change with unknown edge cases.”

**Design.**

- An exhibit is a link to a live file. A move or a removal never touches the file.
- A project's exhibits are groups of ordered items (**gallery**), kept as tracked files in its repo. A scope's branch holds its version, and a merge carries it. The agent commits the files, so awm never disturbs a commit in progress.
- Each scope has a mask that starts blank, kept in awm's scope record. It ends when the scope completes or is deleted. A scope that merges and carries on keeps it.
- An exhibit of another project is a `project:group/title` reference.
- A link `[text](x:group/title)` works in questions and reports, and in what an agent writes in the chat. Houston stores the hidden id for questions and reports, so a rename does not break them.
- A file that an agent only mentions in the chat opens from the chat, and is no exhibit.

**Landed.** The tool `exhibits` in `core/plugins/houston/src/exhibits_tool.rs`, the files through `core/plugins/houston-node/src/exhibits.rs`, the mask in `core/plugins/scopes/src/exhibits.rs`, and the icons in `core/crates/awm-icons` with their search in `core/plugins/kb/src/icons.rs`. `docs/harness-chat/API.md` § Exhibits has the interfaces.

## desk-layout, 2026-12-24

**Question.** How does an exhibit show on a wide screen?

**Tony's words.** “When an exhibit opens, it takes up the entire space of the chat and the exhibit panel. This is one unified panel.” “The chat itself is like a blurred floating panel that can be moved around and is typically docked on the bottom right corner.” “new messages from the agent kind of scroll up, just like how Twitch chat works.” “holding down left Alt and then clicking on a spot would also kind of start a little message pop-up”.

**Design.**

- An open exhibit, plan, report or review fills all but the left column. Closing it gives the three columns back. Questions, approvals and background work stay in the right column.
- A round button at the bottom right opens the chat over the exhibit. It has no panel: each message is a speech bubble over the exhibit, and the bubbles fade out near the top (“no background but messages themselves get a speech bubble”). The chat holds the messages and the message box. A grip shows under the mouse and drags it, and it docks when dropped near the corner. The browser remembers its place. New messages push the others up.
- A green dot on the button says that the agent wrote something while the panel was closed.
- A comment is a pop-up beside its spot, and a bar at the bottom on a phone. Alt with a click opens it on any page, document or image. The button in the bar does the same for pages without Alt.

**Landed.** `App.svelte`, the end of `app.css` and `panel/Comment.svelte`, all in `core/plugins/houston/pages/app/src/`, and `core/plugins/houston/src/sealed.js`.

## polish, 2026-12-24

**Question.** What does the base view need before new features?

**Tony's words.** “Let's defer adding new features for now until the base exhibits view is solid.”

**Design.**

- A page may load libraries from `cdn.plot.ly` and `cdnjs.cloudflare.com`, and nothing else from anywhere. A host that serves files of any user, such as jsDelivr, would let a page load anything.
- `present` still works when a page names something that will not load. It names each address and says how to fix it.
- The browser keeps pages and pictures on its disk, and asks Houston before each use. Sign-out clears them. The daily end of a sign-in does not.
- A tap on a group always ends on that group, also when the gallery refreshes on the way.

**Landed.** `core/plugins/houston/src/files.rs` and `exhibits_tool.rs`. `docs/harness-chat/API.md` § Exhibits has the rules.

## live-site (2026-12-24)

**Question.** Can a page with files and a backend of its own be an exhibit?

**Tony's words.** “All we have is allow it, from the infrastructure side. They will have to build the page and hook it up themselves.”

**Decision.**

- The plugin's manifest allows its page and names the functions it may call. Houston and awm's repository hold no list of sites, so a private plugin stays unnamed here.
- The gateway enforces the list: a service admits Houston for those functions alone.
- The site runs sealed. A ticket in the path stands in for the cookie that a sealed frame cannot send. The ticket is worked out from the sign-in, so it needs no store and no renewal, and it ends with the sign-in.
- The site reaches its own path and no library host.
- The gallery shows the site's `preview.png`, and never runs the site there.
- A comment works in the site and in the frames inside it.
- Houston's page fetches a site's files for it, because Chrome gives a sealed frame a new, empty cache on each open. The page hands over files of that site alone. A real origin per site would cache scripts and pictures too, and needs a name and a certificate of its own.

**Landed.** `core/plugins/houston/src/sites.rs`, and the page's `exhibit` in the gateway. `docs/harness-chat/API.md` § Live sites says what a page has to do.

## page-state, 2026-12-25

**Question.** How does an agent learn what Tony changes in an interactive exhibit?

**Tony's words.** “if the agent does something and then I change something within the exhibit or HTML that they built, they should be able to somehow have like an easy to set up stand-up backend”. On when the agent hears of it: “C. Only when it looks.”

**Design.** Houston is the backend. It keeps a small set of values for each exhibit, which the page and the agent both read and change. An open page changes at once when the agent sets a value. The agent gets no message about a change.

**Landed.** `core/plugins/houston/src/page_state.rs`, `sealed.js` and the verb `exhibits state`. `docs/harness-chat/API.md` § The state of a page has the rules. `docs/exhibits/state-demo.html` is an example.

## manuscript, 2026-12-25

**Question.** How does a reader get from a sentence or a figure to what it rests on?

**Tony's words.** “soem system for an exhibit to partition itself and index the partitions. THen another exhibit can point to those partiions by its index and that gets displayed somehow”. On the form: “maybe manuscript should be an infinite canvase aswell as a sort of tapestry … maybe then we can have just a seed exhibit within an exhibit space that can open multiple exhibits”. On two windows from one exhibit: “different sentences can open a different figure from the same exhibit, so the exhibit is opened twice”. On the lines: “I'd like for the line to go over and essentially circle the sentence or a spot that triggered it”, and “make it to where lines try to not cross, but this can be fairly lazy”.

**Design.**

- An exhibit names its parts, and awm lists them. A link names one part, from a document, a page, a picture or the chat. There is no separate index of evidence.
- The open exhibit is the seed of a canvas. A link opens a window on the side that the link is nearest to, and a chain goes on outward. This one form serves manuscripts and figures, and it replaces the margin and the accordion.
- A window belongs to the link that opened it. It shows one part, with a button for the whole exhibit.
- A line circles what opened the window. Windows stand in the order of their links, so that lines rarely cross. A covered window has a tab.
- An exhibit without an open window looks as it did before.
- Houston remembers the windows of each exhibit.
- A phone shows the same chain, one window at a time.
- Figures open beside the text, not inside it.

**Landed.** `core/plugins/houston/src/parts.rs`, and `panel/Space.svelte` with `lib/space.ts` in the page. `docs/harness-chat/API.md` § Parts and links and § The space of an exhibit have the rules. The example is `docs/exhibits/example/manuscript.md`, in the gallery under Design.

## Refresh, 2026-12-25

Tony: "it looks like the avatar exhibit is not refreshing", then "can I get an explicit refresh button?"

- A live site kept its address when it was built again, so an open one never loaded anew. Its address now carries the version of its entry document, as that of a file does.
- An open exhibit is looked at again every 30 s and when the person comes back to Houston, because another session can change it, and no event tells of a changed file. It loads anew only when its version changed.
- The Refresh button in the bar reads the version again and starts the content over in every window, also when the version is the same. A live site then asks its service for its data again. What the page kept through `state` stays.

**Landed.** `refresh` and `exhibitsChanged` in the page's `lib/state.svelte.ts`, and `panel/SubPanel.svelte`.
