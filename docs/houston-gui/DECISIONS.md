# Houston GUI redesign: decisions

## Purpose & Contents

One section per closed topic, in the order they closed. Open topics are in `STACK.md`. The mock is `mock/index.html`.

## typing-space, 2026-12-21

**Question.** How does the message box on a phone stop wasting space?

**Tony's words.** "Claude gives full width and uses the input space most efficiently". "As soon as the message doesn't fit 1 line. I want the. Clear button to stay. Can we also cap with scroll?" On the mock: "Chat is excellent."

**Design.**
- At rest the box is one line: share, text, mic. With text it also shows clear and send.
- When the text does not fit one line, the box opens. The text takes the full width, and the buttons go in a row under it. It stays open until the box is empty.
- It grows to six lines and then scrolls.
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
- The arrow or the title pulls the bar down over the whole screen, with one card per view. The arrow goes back to the chat. A second pull opens the view that was last open.
- Retire is a power button in the bottom bar of the pulled-down view. It asks for a confirmation above the bar, then goes to the home page. Tony, 2026-12-22: "retire needs a confirm rather than an undo".

**Where it landed.** The mock. Not built.

## status-view, 2026-12-22

**Question.** What do the Status card and page show, and how do the views connect?

**Tony's words.** "status summary can be 2 bars + current tasks ("doing x + 3 others") + running tasks". "I liked your x of y for todo as well". The bars "should slide down into status preview card -> then expand more in full card rather than be redundant".

**Design.**
- Status is the first card. It shows the done count, the two bars with labels, the current task with the number of others, and what runs with its time.
- The bars move from the top bar into the card as it opens, then grow into the Status page. They never show twice.
- The page shows context and quota in full, then Now, To do, Running and Session. It has no heading and no model line, because the bottom bar and the title already say them.
- A bottom bar switches Status and Exhibits and holds Retire. A tap on the open view goes back to the cards. Tony, 2026-12-22, replacing the folder tabs on the right: "intead of side tabs, lets do a bottom nav bar for mobile for the drop down during chat and for the home page. retire can be one of these buttons (with a power symbol?)"
- The page's scroll bar sits in the right margin and can be dragged. It was on the left only to keep clear of the side tabs.

**Where it landed.** The mock. Not built.
